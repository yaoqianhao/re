---
AIGC:
    Label: "1"
    ContentProducer: 001191440300708461136T1XGW3
    ProduceID: 04526fdd866a8c5c9aceee6b83ed2c05_71dd3f9ceadd11f1aa8b525400dc9a98
    ReservedCode1: D9s25o3B2HXHuWMKqSVY/YcBvSn8k7pzgOydOLaiENghGZ/etWdNprJY33j+uBHPG/UL10ZVQNmShGYdZ0AXEX/D0PJ/dmKLnr8EZsq3lakj8xqmw1J1yZjVeU5SAypVFKIzMMw4/bLoSb+Wke5/YeR9N5MktuSjhDGymaY38q14xdmIaKADtLvISw0=
    ContentPropagator: 001191440300708461136T1XGW3
    PropagateID: 04526fdd866a8c5c9aceee6b83ed2c05_71dd3f9ceadd11f1aa8b525400dc9a98
    ReservedCode2: D9s25o3B2HXHuWMKqSVY/YcBvSn8k7pzgOydOLaiENghGZ/etWdNprJY33j+uBHPG/UL10ZVQNmShGYdZ0AXEX/D0PJ/dmKLnr8EZsq3lakj8xqmw1J1yZjVeU5SAypVFKIzMMw4/bLoSb+Wke5/YeR9N5MktuSjhDGymaY38q14xdmIaKADtLvISw0=
---

# r3e 资产层规划：FBX 外部资产加载

> 状态：**P0–P4 已落地**（静态网格、材质贴图、场景 `assets` 段、节点动画、骨骼蒙皮）
> 本文档前半部分是阶段规划，第 11 – 14 章是已实现口径与验收记录。
> 当前代码现状见 [`ARCHITECTURE.md`](ARCHITECTURE.md)；本文档描述「加载 `.fbx` 资产并放入场景」这一阶段的
> 目标、改动面、数据结构、阶段拆分与验收标准。

---

## 1. 为什么是现在

引擎到目前为止刻意保持「零外部资源依赖」：几何只有 `cube / sphere / plane / cylinder` 四种程序化网格，
材质是每物件一个 RGBA 纯色，动画只能靠脚本每帧改 transform。

这条设计让引擎从零到可运行几乎没有门槛，但它同时是当前最大的表达力边界：

| 现状 | 后果 |
| --- | --- |
| 只有 4 种内置网格 | 任何真实造型（角色、载具、场景道具）都做不出来 |
| 无 UV、无贴图 | 表面只能是纯色 + Blinn-Phong 高光 |
| 无动画数据 | 「模型动起来」必须逐帧算三角函数写进脚本 |

`.fbx` 是 DCC 工具链（Blender / Maya / 3ds Max / ZBrush）事实上的通用交换格式，
一个文件里同时带**模型、贴图、材质、动画**四类信息，正好覆盖上述全部缺口。
因此下一步定为：**能加载 `.fbx`，并把其中的资产放进场景**。

---

## 2. 目标与不做的事

### 2.1 目标（本阶段要达成的）

1. 从 `.fbx` 读出**静态网格**（三角化后的顶点位置 / 法线 / UV），作为物件放进场景并按 `Transform` 摆放。
2. 读出**材质**（base color、金属度 / 粗糙度近似映射到现有 Blinn-Phong 参数）与**贴图**
   （支持嵌入贴图与外链贴图两种）。
3. 读出**动画栈**（节点级 TRS 关键帧曲线），能被脚本按名字播放、暂停、循环。
4. 一条命令能加载并看到画面：场景 JSON 里一行 `assets` 声明 + `mesh: "@robot"` 就能出模型。
5. 保持既有设计原则不破：**文本即接口**（资产也是文本里声明）、**热重载**（改场景/脚本 ≤0.4s 生效）、
   **分层单向依赖**（core 不认识 wgpu，render 不认识文件 IO）。

### 2.2 不做的事（明确排除，避免范围失控）

| 排除项 | 理由 |
| --- | --- |
| ~~骨骼蒙皮（skin / joint weights）~~ | 原计划排除，实际作为 P4 单独立项落地（见第 14 章）；主因是它需要独立的顶点属性、关节矩阵通道与绑定姿态口径 |
| ~~形变目标（morph target / blend shape）~~ | 原计划排除；**glTF 侧已作为扩展三十六落地、切线段由扩展三十七补齐**（见第 18.7 节与 ARCHITECTURE §4.20 / §5.28），FBX 的 blend shape 仍不导入 |
| 动画混合 / 状态机 / 过渡 | 属动画系统，不属资产加载；先给「播一个 clip」 |
| FBX 写出（导出） | 引擎只读 |
| 非 FBX 格式（glTF / OBJ / USD） | 分层设计会留出扩展点，但本阶段只做通一条链路 |
| 内嵌编辑器的资产浏览器 | 无 GUI，用 CLI 与 REPL 观测 |
| 纹理压缩（BCn / KTX2） | 先直接 `Rgba8UnormSrgb` 上传 |

---

## 3. 依赖选型

| 候选 | 结论 | 理由 |
| --- | --- | --- |
| **`ufbx`**（0.11） | **采用** | 单文件 C 库（`ufbx.h` / `ufbx.c`），无外部依赖；对 ASCII / 二进制 FBX 7.x 覆盖完整；API 已经把「三角化面」「按材质分组」「嵌入贴图 blob」「动画曲线采样」都做好了；本机已用它成功解析 4 个不同来源的样本文件（见 §9） |
| `fbxcel` | 备选 | 纯 Rust，无 C 工具链依赖，但格式覆盖与文档成熟度不及 ufbx |
| `assimp` | 否决 | 依赖较重、构建链复杂，且把资产转换逻辑藏进 C++ 侧，不利于按引擎需要裁剪 |
| 自写解析器 | 否决 | 二进制 FBX 的类型系统（属性数组、deflate 压缩段）工作量大且没有额外收益 |

引入代价：`ufbx` crate 通过 `cc` 编译一份 C 源码，需要本机有可用的 C 编译器。
本机是 `x86_64-pc-windows-gnu`（MinGW-w64），第一阶段第一件事就是验证 `cargo build` 能过，
不通则退到 `fbxcel`——这条验证放在 P0，避免后面所有工作建在沙地上。

坐标与单位统一：加载时显式设置 `LoadOpts.target_axes = (+X right, +Y up, +Z front)` 与
`target_unit_meters = 1.0`，由 ufbx 在读取阶段完成换算，引擎内部只认「Y 轴向上、单位米」。
（不同 DCC 导出的 FBX 朝向与单位差异极大，实测样本里就有一个 `up = +Z`、`unit = 0.0254`（英寸）的文件。）

---

## 4. 架构落点

### 4.1 新增 crate：`r3e-asset`

```
crates/
├─ r3e-core/     ← 新增纯数据类型（顶点、网格、材质、动画 clip、句柄）
├─ r3e-asset/    ← 新增：FBX 解析、坐标换算、资产缓存、贴图解码
├─ r3e-render/   ← 网格缓存键从枚举改为句柄；新增材质 bind group 与纹理上传
├─ r3e-script/   ← 新增 load_asset / create_asset_node / play_anim 等 API
└─ r3e-app/      ← 组装：场景加载后灌资产、每帧推进动画
```

依赖方向（保持严格单向，不出现环）：

```
app → asset → core
app → render / script / physics → core
asset ↛ render    （asset 只产出 CPU 数据，不碰 wgpu）
render ↛ asset    （render 只吃 core 里的网格/材质数据）
```

**为什么 `Vertex` / `MeshData` 要下沉到 `r3e-core`**：现在它们在 `r3e-render/src/mesh.rs` 里，
若 asset 直接引用会导致 `asset → render`，破坏「render 是叶子」的结构。
下沉后这两个类型只是 `[f32; N]` 数组 + `Vec<u32>`，不含任何图形 API 概念，core 的无依赖约束依然成立。

### 4.2 句柄化：`MeshKind` 从值类型变引用类型

这是**唯一的结构性改造**，也是文档里早就标注的坑（见 ARCHITECTURE 第 12 章）。

```rust
// crates/r3e-core/src/node.rs —— 已落地
pub enum BuiltinMesh { Cube, Sphere, Plane, Cylinder }   // 原 MeshKind 的内置部分，语义不变

pub struct AssetId(pub u32);         // 由归一化路径的 FNV-1a 散列生成，跨会话稳定

pub enum MeshRef {
    Builtin(BuiltinMesh),
    Asset { asset: AssetId, mesh: u32 },   // 资产内的第 mesh 个子网格
}

// crates/r3e-core/src/mesh.rs —— 已下沉
pub struct Vertex { pub position: [f32; 3], pub normal: [f32; 3], pub uv: [f32; 2] }
pub struct MeshData { pub vertices: Vec<Vertex>, pub indices: Vec<u32> }

// crates/r3e-asset/src/lib.rs —— 资产层的富数据（比 MeshData 多材质分区与元信息）
pub struct MeshAsset {
    pub positions: Vec<[f32; 3]>,    // 已过 geometry_to_world（单位与轴向换算在此完成）
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,          // 已按 v' = 1 - v 翻转
    pub indices: Vec<u32>,           // 角点号已映射为顶点号
    pub material_parts: Vec<MaterialPart>,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    pub node_local_matrix: [[f32; 4]; 4],
    // name / node_path / source_path / source_{vertex,face,triangle}_count
}
```

> 命名差异说明：`MeshKind` 拆成 `BuiltinMesh`（内置四件套）+ `MeshRef`（引用），
> 这样内置网格与资产网格在类型上不再混为一谈；`render` 侧按 `MeshRef` 建 `MeshCache`，
> 而不是按「枚举 + 资产 id」两套键。

连带的三个语义变化：

1. **`Scene` 多一张表**：`meshes: HashMap<AssetId, MeshAsset>` + `asset_index: HashMap<String, AssetId>`。
   网格数据与场景同寿命，`despawn` 物件**不回收**网格（多个物件可共享同一份）。
2. **场景 JSON 的 `mesh` 字段**：仍接受 `"cube"` 等内置名（向后兼容），新增 `"@robot"` 形式指向 `assets` 段声明。
3. **物理碰撞体推导**：`MeshKind::Asset` 没有天然的半尺寸，`BodyDesc::infer` 改为读 `MeshAsset::aabb`
   （AABB 盒）——脚本 `attach_body` 对导入模型立即可用，不做凸包。

### 4.3 渲染侧：分组键与材质

```rust
// 现状：groups: Vec<(MeshKind, Range<u32>)>，固定 4 组
// 计划：groups: Vec<(MeshKey, Range<u32>)>，按实际使用的网格 key 排序分组
enum MeshKey { Builtin(MeshKind), Asset(AssetId) }
```

- 网格缓存 `HashMap<MeshKey, GpuMesh>` 惰性上传，key 相同即复用；
- 顶点缓冲布局扩到 `stride 32`：`position(12) + normal(12) + uv(8)`；
- 材质从「实例上的 `color: vec4`」升级为**材质表**：`Vec4 base_color + 3 个标量参数 + 贴图句柄`，
  按材质建 bind group（`texture_2d + sampler + material uniform`）；
  `InstanceRaw` 增加一个 `material_index: u32`（实例缓冲 80 → 96 字节，仍 16 字节对齐）；
- 没有材质的物件走默认材质（base_color = 原 `color`，无贴图），**行为与现在完全一致**。

draw call 上限从「≤4」变成「≤ 使用的网格数 × 材质数」。这是外部资产的固有代价（每个子网格顶点缓冲不同），
优化留到 P2 之后：把同一材质的子网格合并进大缓冲、用 `draw_indexed` 的 range 切分，可压回「≤ 材质数」。

### 4.4 动画：节点级 TRS 播放器

```rust
// core
pub struct AnimClip {
    pub name: String,
    pub duration: f32,               // 秒
    pub tracks: Vec<AnimTrack>,      // 每个 track 对应一个节点相对路径
}

pub struct AnimTrack {
    pub target: Vec<String>,         // 节点路径，如 ["Hips", "Spine", "Head"]
    pub keys: Vec<AnimKey>,          // 已按时间排序
}

pub struct AnimKey { pub t: f32, pub pos: Vec3, pub rot: Quat, pub scale: Vec3 }

// Node 上增加
pub anim: Option<AnimState>,         // { clip: AssetId, time: f32, speed: f32, looping: bool }
```

- 采样在 `app` 帧序里、`scripts.tick` 之后、`physics.step` 之前：对每个带 `AnimState` 的节点，
  `time += dt * speed`（`looping` 时取模），线性插值出 TRS 写回 `transform`。
- 曲线插值模式（linear / step / cubic）在加载阶段统一 bake 成线性关键帧，运行时只做一次 lerp/slerp——
  避免把三种插值模式的分支带进每帧热路径。
- 动画作用的是**节点自身的 `transform`**，因此与脚本 `set_pos` 会互相覆盖：同一物件
  「脚本驱动」与「动画驱动」二选一，规则写进文档与 README，不做优先级仲裁。

### 4.5 资产缓存与热重载

```rust
pub struct AssetDb {
    cache: HashMap<PathBuf, CachedAsset>,   // key = 规范化绝对路径
}
struct CachedAsset {
    mtime: SystemTime,
    size: u64,
    meshes: Vec<MeshAsset>,
    materials: Vec<MaterialAsset>,
    images: Vec<ImageAsset>,     // 已解码的 RGBA8
    clips: Vec<AnimClip>,
}
```

- 缓存键带 `mtime + size`：文件变了就重新解析，没变就复用，避免每次热重载重读几百 MB。
- 贴图外链路径解析：先按 FBX 内记录的相对路径相对 FBX 所在目录找，再退到「只取文件名、查 FBX 目录及其 `textures/` 子目录」。
  找不到不报错退出，只 `warn` 并退化为该材质无贴图。
- 嵌入贴图（`texture.content` 非空）直接取 blob 解码，不落盘。
- 热重载链路不变：**重放场景 → 重跑脚本**，资产表随之重建；`AssetDb` 的缓存让「重放」不付出重复解析代价。

---

## 5. 对外接口（文本，全部保持可手写）

### 5.1 场景 JSON（P2 已按此口径实现）

```json
{
  "name": "fbx_demo",
  "assets": [
    { "path": "D:/models/robot.fbx", "position": [0, 0, 0], "scale": [1, 1, 1] },
    { "path": "D:/models/robot.fbx", "position": [3, 0, 0] },
    { "path": "D:/models/weapon.fbx", "spawn": false }
  ],
  "objects": [
    { "name": "sword", "mesh": "asset:D:/models/weapon.fbx#0", "position": [1, 1, 0] }
  ]
}
```

- `assets[].path`：绝对路径或相对**场景文件所在目录**的路径；导入后按网格逐个 spawn 成物件。
- `assets[].position / rotation / scale`（可选）：该资产所有网格的整体变换；不写就是单位变换。
  用 `EXT_mesh_gpu_instancing` 的资产，这个整体变换乘在**实例 TRS 的外层**（参考渲染器的
  `worldTransform · instanceMatrix`），`rotation` 为**角度制**（与 `ObjectDesc.rotation` 同口径）。
- `assets[].spawn`（可选，默认 `true`）：写 `false` 表示只导入不 spawn，供 `asset:` 引用或脚本使用。
- `mesh: "asset:<路径>#<序号>"`：序号是资产内网格下标（`--dump-asset` 可查）。
  路径大小写、`/` 与 `\` 不敏感（`AssetId::from_path` 内部归一化）。
- 同一路径被多条声明或命令行同时引用 = 只解析一次、只上传一次 GPU 缓冲（命令行的声明排在最前）。

### 5.1.1 光照阴影段（阶段三 D）

```json
"light": {
  "direction": [-0.55, -0.62, -0.35],
  "color": [1.0, 0.95, 0.88],
  "intensity": 1.25,
  "ambient": [0.12, 0.14, 0.18],
  "shadow": {
    "enabled": true,
    "size": 2048,
    "ortho_size": 0.0,
    "bias": 0.0015,
    "normal_bias": 1.5,
    "distance": 2.0,
    "strength": 1.0
  }
}
```

| 字段 | 默认 | 说明 |
| --- | --- | --- |
| `enabled` | `true` | 关闭后整帧跳过阴影 pass，零开销 |
| `size` | `2048` | 阴影贴图边长，夹到 64..8192；改值会重建纹理 |
| `ortho_size` | `0` | 正交相机半宽；0 = 按场景包围球自适应 |
| `bias` | `0.0015` | 深度比较偏移，抑制自阴影条纹 |
| `normal_bias` | `1.5` | 沿法线的世界空间偏移（按纹素换算），斜射面抗 acne |
| `distance` | `2.0` | 光源后退距离 = 包围球半径 × 该值 + 1 |
| `strength` | `1.0` | 阴影强度 0..1 |

### 5.1.2 环境探针段（扩展十二：IBL）

```json
"environment": {
  "sky_zenith": [0.16, 0.26, 0.52],
  "sky_horizon": [0.62, 0.56, 0.48],
  "ground": [0.075, 0.068, 0.06],
  "sun_dir": [0.42, 0.84, 0.33],
  "sun_color": [1.0, 0.95, 0.86],
  "sun_intensity": 1.4,
  "intensity": 1.0
}
```

| 字段 | 默认 | 说明 |
| --- | --- | --- |
| `sky_zenith` | `[0.18, 0.24, 0.36]` | 天顶色（线性 RGB，每通道夹 0..16） |
| `sky_horizon` | `[0.30, 0.33, 0.38]` | 地平线色；与天顶色一起构成上半球 |
| `ground` | `[0.10, 0.09, 0.08]` | 下半球（地面反弹色） |
| `sun_dir` | `[0.422, 0.845, 0.329]` | 指向太阳的方向，读入即归一化（零向量回退正上方） |
| `sun_color` | `[1.0, 0.96, 0.90]` | 太阳色，与 `sun_intensity` 相乘后进高光与球谐 |
| `sun_intensity` | `1.15` | 太阳强度，夹 0..16；为 0 时太阳项整段消失 |
| `intensity` | `1.0` | 环境总强度，夹 0..8，整体乘在天空 / 地面 / 太阳项上 |

**省略该段 = 关闭环境探针**，漫反射退回 `light.ambient` 常数项，画面与扩展十二之前一致。
存档时若与环境缺省完全一致，序列化会省略该段（`is_default()` 判定）。

### 5.1.3 后处理段（扩展十三：HDR 链）

```json
"postfx": {
  "exposure": 0.35,
  "tonemap": "aces",
  "fxaa": true,
  "bloom": {
    "enabled": true,
    "threshold": 1.0,
    "knee": 0.5,
    "intensity": 0.25
  }
}
```

| 字段 | 默认 | 说明 |
| --- | --- | --- |
| `exposure` | `0.0` | 曝光（EV），夹 -8..16；0 = 原值，+1 = 亮一倍 |
| `tonemap` | `"none"` | `"none"`（只 clamp）/ `"reinhard"` / `"aces"`；**认不出的名字在载入时报错**，不静默回落 |
| `bloom.enabled` | `false` | 泛光总开关；关闭时整条泛光链路跳过 |
| `bloom.threshold` | `1.0` | 亮部阈值，夹 0..64；高于它的部分才进光晕 |
| `bloom.knee` | `0.5` | 软膝宽度，夹 0..8；0 = 硬阈值（边缘会有台阶） |
| `bloom.intensity` | `0.18` | 光晕强度，夹 0..4 |
| `fxaa` | `false` | FXAA 开关，在 composite 里做，零额外 pass |

**省略该段 = 直通**（曝光 0、曲线 `none`、无泛光、无 FXAA），画面与扩展十三之前逐像素一致；
离屏 `Rgba16Float` HDR 目标仍然常开（每像素 8 字节），这样任何场景都能吃到 HDR 而不必先写后处理段。
存档时若与缺省完全一致，序列化会省略该段（`is_default()` 判定）。

演示场景 `assets/scene_hdr.json` 三件套：高亮自发光条（测高光是否被切平）、
三档粗糙度金属球（测泛光随粗糙度的扩散）、环境探针（提供 HDR 环境亮度）。

### 5.2 脚本 API（新增）

| 函数 | 说明 |
| --- | --- |
| `load_asset(name, path) -> bool` | 运行时加载，返回是否成功 |
| `create_asset_node(name, asset, x, y, z) -> bool` | 用资产建物件（可选 `submesh` 版本） |
| `asset_info(name) -> string` | 统计摘要：子网格数 / 顶点数 / 材质数 / 贴图数 / 动画名列表 |
| `anim_clips(name) -> array` | 该资产可播放的动画名 |
| `play_anim(node, clip, looping) -> bool` | 给物件挂上播放器 |
| `stop_anim(node) -> bool` | 停止并保留当前姿态 |
| `set_anim_speed(node, s) -> bool` / `anim_time(node) -> f64` | 调速 / 读进度 |
| `set_material_color(node, r, g, b)` | 覆盖材质基色（调试用） |

### 5.3 命令行

| 参数 | 说明 |
| --- | --- |
| `--dump-asset <fbx>` | 只解析并打印统计后退出，不进窗口。P0/P1 的验证手段，也是排查「模型加载了但看不见」的第一入口 |
| `--asset <fbx>` | 导入 FBX，并按资产内节点路径逐个 spawn 到场景（可重复传入多个文件），已落地 |
| `--assets-root <dir>` | 场景 `assets` 段里相对路径的解析根。不指定时按场景文件目录；指定后资产可集中放在一个公共目录，场景文件可随意挪位置。**已落地（阶段三 A）** |

---

## 6. 阶段拆分与验收

按「可独立验证、每阶段结束都能跑起来」切分，每阶段一个提交：

### P0：管道打通（不含渲染）—— ✅ 已完成

- 新建 `r3e-asset` crate，接 `ufbx`，完成坐标/单位换算与三角化；
- `--dump-asset` 打印：子网格数 / 顶点与三角形数 / 材质名 / 贴图（嵌入 or 外链 + 是否存在）/ 动画名与时长；
  「蒙皮 AABB」段只在资产含 `skins` 时出现，「实例化包围盒（实例 AABB）」段只在**真用
  `EXT_mesh_gpu_instancing`** 时出现 —— 静态资产的报告与旧版逐字节一致；
- 验收：对 4 个来源不同的样本（Blender 2.7x、Blender 2.9x 带嵌入贴图、3ds Max 带外链贴图、Maya 带动画）
  统计数字全部正确，且 MinGW 下 `cargo build` 零 warning。
- **不碰渲染器**，风险最低，先把「解析对不对」这件事单独坐实。

### P1：静态网格进场景 —— ✅ 已完成（2026-10-23）

- `Vertex` / `MeshData` 下沉 core，加 `uv` 字段，`stride 24 → 32`；
- `MeshKind::Asset(AssetId)` + `Scene::meshes` 表 + 场景 JSON `assets` 段；
- render 的网格缓存键改为 `MeshKey`，分组数量动态化；
- `bootstrap` 里按 `assets` 段预加载；
- 验收：`assets/scene_fbx.json` 能显示导入模型的正确造型与朝向；1000 个导入物件仍是「网格数」次 draw call。

### P2：材质与贴图 —— ✅ 已完成（2026-10-24）

- 材质表 + 每材质 bind group + 纹理上传（`Rgba8UnormSrgb`，UV 采样）；
- `MaterialAsset` 字段映射：`pbr.base_color` → `base_color`；`pbr.metallic` / `pbr.roughness` 直通到 PBR 三旋钮
  （阶段十一起不再退化成「高光指数 + 强度」近似，见 [`ARCHITECTURE.md`](ARCHITECTURE.md) §4.7）；
- 采样器：`Linear` + `Repeat`，无 mipmap（后续可加）；
- 验收：带贴图样本（嵌入 + 外链各一）颜色正确、无 UV 错位、无上下颠倒（FBX 的 V 轴与 wgpu 的 UV 原点不同，需显式翻转）。

### P3：节点级动画 —— ✅ 已完成（2026-10-24）

- `AnimClip / AnimTrack / AnimInstance` + 每帧采样（线性插值 + 时间轴重基），骨架节点树按路径建；
- 场景 JSON `anim` 段 + 脚本 `play_anim` / `set_anim_clip` 系列 + `--dump-anim` / `--show-bones`；
- 验收：老虎样本 7 个片段可轮播，`speed` / `looping` / 切片段生效，细节见第 13 章。

### P4：骨骼蒙皮 —— ✅ 已完成（2026-10-24）

- `SkinData`（关节表）/ `SkinInstance`（场景侧绑定 + 每帧关节矩阵）落在 `r3e-core::skin`；
  `Vertex` 加 `joints(u16x4) / weights(f32x4)`，`stride 32 → 56`；
- 资产层从 ufbx `skin_deformers → clusters` 提取关节与每顶点权重，`MeshAsset.skin` 填槽位；
- 渲染层 `group(2)` 关节矩阵 storage buffer（4096 槽位、256 KiB）+ 顶点着色器 LBS，
  实例数据加 `joint_base`；
- 验收：老虎样本 37 关节 / 3084 顶点带权重，4 s 内蒙皮质心位移 0.164、四肢逐顶点形变，
  整体平移实例不产生形变。细节见第 14 章。

---

## 7. 风险与对策

| 风险 | 影响 | 对策 |
| --- | --- | --- |
| `ufbx` 的 C 源码在 MinGW 下编译不过 | 整条链路阻断 | P0 第一件事就验证；不通则切 `fbxcel`（纯 Rust），数据结构不变 |
| 不同 DCC 的轴向/单位差异 | 模型躺倒、比例离谱 | 统一由 `LoadOpts.target_axes` + `target_unit_meters` 在解析期解决，引擎内部只认 Y-up / 米 |
| FBX 的 UV 原点与 wgpu 相反 | 贴图上下颠倒 | 加载期将 `v` 翻转为 `1.0 - v`，并在文档中固化这一约定 |
| 顶点去重导致顶点数暴涨 | 内存与带宽 | 按 `(pos_idx, normal_idx, uv_idx)` 三元组做哈希去重，硬边法线天然被保留 |
| 子网格过多导致 draw call 暴涨 | 帧率下降 | P2 后做「同材质合并大缓冲 + range 绘制」；P1 先如实记录实测上限 |
| 动画曲线插值模式差异（linear/step/cubic） | 动画抖动或跳变 | 加载期 bake 成线性关键帧，运行时只做 lerp；step 用重复帧点表达 |
| 资产失控（大文件、贴图未找到） | 启动卡顿、材质全黑 | 缓存 + `warn` 降级 + `--dump-asset` 可观测；单文件超过阈值时打印耗时 |

---

## 8. 与既有设计原则的对齐

| 原则 | 本阶段如何继续成立 |
| --- | --- |
| 零外部资源依赖 | **被有条件放宽**：内置 4 种网格与默认材质仍在，没有 FBX 的工程照样 `cargo run` 出画面；兜底场景不含资产 |
| 文本即接口 | 资产声明写在场景 JSON，加载/播放由脚本一行调用，`--dump-asset` 可命令行验证 |
| 分层单向依赖 | `render` 仍不认识文件 IO 与 ufbx，`core` 仍不认识 wgpu；新 crate 只向上提供 CPU 数据 |
| 单一真源 | 网格与动画数据挂在 `Scene` 上，脚本/渲染/物理读同一份，不引入第二套副本 |
| 热重载 | 重放场景 + 资产缓存（mtime/size 键），改 FBX 后 ≤0.4s 生效 |
| 可无头测试 | `r3e-asset` 的解析与采样是纯 CPU 逻辑，可在无窗口测试里断言顶点数、包围盒、动画采样值 |

---

## 9. 已完成的前置验证（本规划的实测依据）

以下结论来自本机真实跑过的解析验证，不是纸面推断：

| 样本来源 | 内容 | 验证结果 |
| --- | --- | --- |
| Blender 2.72 导出 | 纯立方体 | 8 顶点 / 12 三角形，无 UV、无材质——说明「没有 UV 的网格」必须能正常退化 |
| Blender 2.93 导出 | 嵌入贴图 + PBR 材质 | 1 个材质（`base_color = 0.8`，`base_color_texture` 有效），5 张贴图全部为内嵌 blob 且解出可用图片 |
| 3ds Max 2009 导出 | 外链贴图 + 英制单位 | `unit = 0.0254`、`up = +Z`（证实单位/朝向必须显式换算），外链 PNG 能按记录路径找到 |
| Maya 导出 | 动画栈 | `Take 001`，时长 2 s，10 个关键帧，曲线可采样 |

同时确认了 ufbx 侧的关键 API 形态：`Mesh` 提供按索引访问的 `vertex_position / vertex_normal / vertex_uv` 与面材质分组、
`Material` 有 `fbx`（Phong 系）与 `pbr` 两组映射、
`Texture` 同时提供 `filename`（外链）与 `content`（嵌入 blob）、
`AnimStack → layers → anim_values → curves` 是标准的四级结构。
这决定了 §4 的数据结构可以按「直接映射」而不是「强行归一」来设计。

---

## 10. 验收总纲

单次 `cargo run` 满足以下全部条件，视为本阶段完成：

1. 场景 JSON 声明一个 FBX，画面出现该模型，朝向、比例、位置正确；
2. 贴图正确显示（嵌入与外链各一），无 UV 错位与上下颠倒；
3. 播放指定动画名，模型连续动起来，`speed` / `looping` 生效；
4. 同一资产被 N 个物件引用时，解析与 GPU 上传各只发生一次；
5. 改 `.fbx` 文件或改 `scene.json` 后 ≤0.4s 自动生效，无需重启；
6. 没有 FBX 的默认场景行为与现在逐像素一致（回归不破）；
7. `cargo build --release` 零 warning，`cargo test` 全绿。

---

## 11. P1（M1 静态网格）实施现状

### 11.1 落地的模块与职责

| 位置 | 内容 |
| --- | --- |
| `crates/r3e-core/src/mesh.rs` | `Vertex`（pos/normal/uv，stride 32）+ `MeshData`（纯 CPU，无 wgpu/ufbx 依赖）+ `MeshProvider` trait |
| `crates/r3e-core/src/node.rs` | `BuiltinMesh` / `AssetId` / `MeshRef`；`Node.mesh` 由 `MeshKind` 改为 `MeshRef` |
| `crates/r3e-asset/src/lib.rs` | `ufbx` 解析、`AssetLibrary`、`AssetEntry`、`MeshAsset`、`MaterialPart`、`TextureInfo`/`MaterialInfo`、`dump_fbx` |
| `crates/r3e-render/src/mesh.rs` | `MeshCache`：键 `MeshRef`，按 `MeshProvider` 取 `MeshData` 惰性上传 GPU |
| `crates/r3e-render/src/renderer/mesh_cache.rs` | 顶点布局 32 字节、`Arc<dyn MeshProvider>` 注入点（不再依赖 `r3e-asset`） |
| `crates/r3e-app/src/main.rs` | `--asset` / `--dump-asset`、`spawn_asset_nodes`、启动时注入资产库 |

**依赖边界（已核实）**：`cargo tree -p r3e-render` 中不存在 `r3e-asset` 与 `ufbx`；
`r3e-core` 依旧不依赖 wgpu / ufbx；`r3e-asset` 不依赖 render。

### 11.2 三个关键实现口径（踩过的坑，后续不得回退）

1. **顶点必须按「角点」拆分**：`ufbx` 的 position / normal / uv 是三套独立索引空间
   （`mesh.vertex_indices[c]`、`vertex_normal.indices[c]`、`vertex_uv.indices[c]`）。
   以 `(pos_ix, nrm_ix, uv_ix)` 三元组哈希去重生成顶点，输出顶点数才会大于 ufbx 顶点数
   （Npc1：ufbx 1271 → 输出 4708），这是 UV 接缝与硬边被正确拆开的标志。
   **反例**：直接拿 ufbx 顶点号当索引，会得到越界索引（如 4707 > 1271），几何必然错乱。
2. **索引必须二次映射**：`ufbx::triangulate_face_vec` 输出的是角点号，需经 `corner_to_vertex`
   转成输出顶点号后再进索引缓冲。
3. **AABB 与顶点位置统一走 `geometry_to_world`**：单位缩放与轴向转换由根节点矩阵承担，
   与 M0 探针结论一致；`MeshData::aabb()`（局部顶点统计）与 `MeshAsset::aabb_*`（世界空间）不可混用。

### 11.3 验收记录

`cargo build --workspace` exit=0，零 warning（MinGW，x86_64-pc-windows-gnu）。

| 样本 | ufbx 顶点/三角 | 输出顶点/三角 | AABB（世界） | UV |
| --- | --- | --- | --- | --- |
| Npc1/test.FBX | 1271 / 2140 | 4708 / 2140 | `(-0.683,-0.000,-0.472)~(0.683,1.564,0.330)` | 有效，u 0.003~0.997 |
| tirger.fbx | 1018 / 1028 | 3084 / 1028 | `(-0.514,-0.016,-2.089)~(0.493,1.846,1.621)` | 有效 |
| Weapon/Test/test.FBX | 1179 / 1084 | 3252 / 1084 | `(-0.228,-0.768,-0.653)~(0.228,3.811,0.653)` | 有效，u 0.004~0.983 |

AABB 与独立校验工具（`D:\_probe\aabb_check`，直接调 ufbx 复算）三例完全一致；
窗口化联调 3 个资产 spawn 成功、网格上传 GPU，人形造型完整无炸面。

### 11.4 尚未做（P3 及之后）

- 场景 JSON 的 `assets` 段已接通（见第 12 章），`--assets-root` 已落地（阶段三 A）；
- 物理体推导已用上真实 AABB（阶段三 A），脚本 `attach_body` 对导入模型立即可用；仍不做凸包/网格碰撞；
- 顶点未去重到「位号级」共享（角点级拆分是有意为之，压缩留到后续 LOD 阶段）；
- 法线贴图 / AO / 金属粗糙度贴图未进通道，目前只有 `base_color` 贴图参与着色。

## 12. P2（材质贴图 + 场景 assets 段）实施现状

### 12.1 落地的内容

| 位置 | 内容 |
| --- | --- |
| `crates/r3e-core/src/mesh.rs` | `MeshPartData`（索引区间 + 材质下标）、`MaterialData`（base_color / metallic / roughness / base_color_texture）、`TextureImage`；`MeshProvider` 增加 `mesh_parts` / `material` / `texture` |
| `crates/r3e-asset/src/lib.rs` | 贴图解码（`image` + tga/bmp 特性，按扩展名兜底）、材质因子提取、`mesh_parts` 分区输出 |
| `crates/r3e-render/src/renderer/material.rs` | `MaterialCache`（材质 uniform + 贴图 view + 采样器）、bind group 1、按 `GpuPart` 逐段 `draw_indexed` |
| `crates/r3e-render/src/shader.wgsl` | `group(1)` 材质 uniform 与贴图采样，albedo = 物件色 × 材质因子 × 贴图 |
| `crates/r3e-runtime/src/app.rs` | 场景 `assets` 段导入 + 按声明 spawn（position/rotation/scale/`spawn:false`）、路径去重 |
| `crates/r3e-core/src/scene.rs` | `from_json_str` 剥 UTF-8 BOM（PowerShell/记事本保存的场景不再解析失败） |

### 12.2 关键口径（后续不得回退）

1. **贴图三级回退**：`filename` 能读 → 用外部文件；否则用 `content` 嵌入字节；再失败 → 白纹理。
   缺贴图的材质仍然可渲染，只是纯色。
2. **解码要带扩展名提示**：FBX 内嵌图片的字节流没有名字，`image` 无法猜格式（老虎样本的
   嵌入 TGA 就解码失败过）。`decode_image_bytes` 必须带上贴图名做扩展名兜底。
3. **FBX 缺省因子归一**：FBX 默认 `diffuse = 0.588`，带贴图时它是缺省值而非美术意图，
   必须归一到 1.0，否则贴图被额外压暗 41%。
4. **颜色不再走顶点色**：资产节点颜色固定白色，材质因子只在 bind group 里生效一次；
   两处都乘会二次压暗（M1 的临时做法已在 P2 移除）。
5. **分段绘制**：`mesh_parts` 为空时渲染层补「整网格一段」的默认材质，越界分区裁切，避免 draw 越界。

### 12.3 验收记录

`cargo build --offline --workspace` exit=0，零 warning。

| 验证项 | 结果 |
| --- | --- |
| 老虎样本（内嵌 TGA） | 贴图上传 GPU 256×256，窗口中可见条纹毛色 |
| Npc1 样本（外部 PNG） | 贴图上传 GPU 512×512 |
| 场景 `assets` 段（两条声明同一 FBX，一条 `spawn:false`） | 只导入一次、只 spawn 1 个节点，日志与画面一致 |
| 场景 JSON 带 BOM | 正常解析（此前会报 `expected value at line 1 column 1`） |


## 13. P3（节点级动画 + 骨架节点树 + 片段切换）实施现状

P3 已落地：FBX 动画栈 → `AnimClip`，按骨架节点路径建节点树，逐帧采样写 `Transform`，
脚本与场景 JSON 都能声明/切换片段。P3 阶段蒙皮尚未接入，只动「节点变换」这一层；
**P4 已在同一套骨架节点树上补上蒙皮**，见第 14 章。

### 13.1 落地的内容

| 位置 | 内容 |
| --- | --- |
| `crates/r3e-core/src/anim.rs` | `AnimClip`（名/时长/轨道）、`AnimTrack`（节点路径 + T/R/S 关键帧）、`AnimKey`、`AnimInstance`（时间轴 + 速度 + 循环 + `AnimBinding`） |
| `crates/r3e-core/src/scene.rs` | `update_animations(dt)`、`play_anim/stop_anim/set_anim_speed/set_anim_time/anim_time/anim_names/add_anim_instance/prune_anim_bindings`；片段注册表 `register_anim_clip/anim_clip_names/set_anim_clip` |
| `crates/r3e-asset/src/lib.rs` | 从 `scene.anim_stacks` 提取全部栈（`time_begin` 重基到 0）、从 `scene.nodes` 提取节点树（local TRS + parent 下标 + 路径） |
| `crates/r3e-runtime/src/app.rs` | `spawn_asset_anim`：按节点路径建骨架节点树（`<资产名>/<节点路径>`）、按 `node_index` 绑轨道、建播放器；`--show-bones` 挂标记方块 |
| `crates/r3e-script/src/api.rs` | `anims/anim_of/anim_info/anim_clip/anim_clips/play_anim/stop_anim/set_anim_clip/set_anim_speed/set_anim_time/anim_time/set_anim_looping/anim_playing` |
| `crates/r3e-app/src/main.rs` | `--dump-anim <fbx>`、`--anim-clip <名>`、`--show-bones` |
| `scripts/anim_demo.rhai`、`assets/scene_anim.json` | 演示：每 3 秒轮播该资产 7 个片段，打印实例与片段信息 |

### 13.2 关键口径（后续不得回退）

1. **时间轴重基**：ufbx 的 `AnimStack.time_begin` 不一定是 0（Maya 样本是 0.234），
   提取时统一 `t -= time_begin`，否则起播瞬间会跳帧；`AnimClip.duration = time_end - time_begin`。
2. **绑定靠 `node_index` 而非名字**：轨道与骨骼同名的情况并不罕见（Blender 常见 `Bone.001`），
   `AnimBinding` 同时记 `node_index` 与 `path`，切片段时按 `node_index` 优先、`path` 兜底重绑。
3. **切片段 = 原地重绑**：`set_anim_clip` 复用同一个 `AnimInstance`（不重建节点树、不重置节点位姿），
   时间归零后按新片段采样；同一骨架不同动作严禁重复 `spawn`。
4. **空片段降级**：`AnimClip` 无轨道（如只含单帧的 `sleep_loop`）时不建实例，只 `warn`，不阻断资产导入。
5. **非循环到点即停**：`looping: false` 在 `duration` 处停止并保留末帧姿态，不回 0。
6. **场景重建后必须补挂**：`ScriptHost` 增加 `rebuild_hook`，场景热重载 / F5 重放 JSON 后由 app
   把资产节点与动画实例重新 spawn 回去，且要早于脚本 `on_start`（否则 `anims()` 为空）。
7. **脚本先于资产是错序**：启动顺序固定为「建场景 → spawn 资产与动画 → 载入脚本」，`on_start` 才能枚举到实例。
8. **标记方块是调试件**：`--show-bones` 的方块尺寸按资产缩放反算（`0.25 / scale`），
   贴在骨骼节点本地原点，常被网格包住看不清——确认动画请用 `--anim-clip` 逐个对照或看日志位移。

### 13.3 验收记录

`cargo build -p r3e-app` exit=0；`cargo test -p r3e-core` 5 passed（动画采样、非循环停止、
速度缩放、切片段重绑，以及旧的场景用例）。

| 验证项 | 结果 |
| --- | --- |
| 老虎样本 `--dump-anim` | 7 个栈：`atk / atk2 / die / free / idle_loop / run_loop / sleep_loop`，时长 0.03–2.93s，位移最大轨道幅度合理 |
| 场景声明 `anim: { clip: "idle_loop" }` | 日志 `动画实例 \`tirger/idle_loop\`：40 条轨道 / 2.10s / 播放中` |
| 骨骼位移探针 | 26s 内 `tirger/.../Bone03` 世界位移 0.131，证明采样真的写进了节点 TRS |
| 脚本轮播 7 个片段 | 每 3 秒一条 `切到 tirger/<片段>`，切换后轨道数仍 40、时长为该片段自身时长、时间归零 |
| 脚本热重载（改 `.rhai` 触发） | 日志 `资产节点已随场景重建补挂: 1 个` + `动画实例数: 1`，模型与动画未丢失 |
| 窗口渲染 | 老虎模型正常显示（贴图/材质沿用 P2），骨架标记方块被网格包住、肉眼难辨，见 13.2-8 |

### 13.4 尚未做（P3 范围外）

- ~~**蒙皮（P4）**~~：已在 P4 落地（见第 14 章），四肢逐顶点形变已生效。
- **动画混合/分层**：阶段三 C 已补 cross-fade（见第 16 章），仍无 upper-body mask 与 additive 叠加。
- ~~**场景 JSON 改 `assets` 段的热生效**~~：已在阶段三 A 落地——热重载时比较 `assets` 声明，
  变了才重新导入并换库，没变则连资产都不重导；但**运行时脚本已改过的 `anim` 参数**仍会被
  `set_anim_clip` 的运行时状态覆盖，改片段请重启确认。
- ~~**`--assets-root`**~~：已落地（阶段三 A）。
- ~~**物理 AABB**~~：已落地（阶段三 A），`ColliderDesc::infer_with / from_node_with` 用真实 AABB 推导半尺寸。

## 14. P4（骨骼蒙皮）实施现状

P4 已落地：FBX 的 `skin_deformers` 变成引擎侧的关节绑定，动画推进节点 TRS 后由
`update_skinning` 折算成关节矩阵，顶点着色器做线性混合蒙皮（LBS）。老虎样本的四肢现在真正形变。

### 14.1 落地的内容

| 位置 | 内容 |
| --- | --- |
| `crates/r3e-core/src/mesh.rs` | `Vertex` 加 `joints: [u16; 4]` / `weights: [f32; 4]`（stride 56）、`Vertex::is_skinned()`、`with_skin()` |
| `crates/r3e-core/src/skin.rs` | `SkinData`（关节表）、`SkinJoint`、`SkinInstance`（`SkinBinding` 静止姿态 + 逆绑定矩阵、`joint_matrices`）、`solve()` / `update_skinning()`、`MAX_JOINT_MATRICES = 4096` |
| `crates/r3e-core/src/scene.rs` | `skins` 表与 `add_skin / skin_of / update_skinning / prune_skins`；`update_world_transforms` 末尾自动求解 |
| `crates/r3e-asset/src/lib.rs` | `skin_deformers → clusters` 提取关节（`node_index` / `path` / `bind_to_world`）与每顶点 `joints/weights`（归一化、超 4 权重取大者），`MeshAsset.skin: Option<u32>`、`AssetEntry.skins`、`skin_stats()` |
| `crates/r3e-render/src/mesh.rs` | 顶点属性 5 个（`0..=4`，`3 = Uint16x4`、`4 = Float32x4`）；`InstanceRaw` 加 `joint_base`（location 10），stride 96 |
| `crates/r3e-render/src/shader.wgsl` | `@group(2) @binding(0) u_joints: array<mat4x4>`；`skin_matrix()` 做 LBS，权重全 0 时跳过取样（内置网格零成本） |
| `crates/r3e-render/src/renderer/instancing.rs` | 关节 storage buffer + bind group + pipeline layout `group(2)`；`prepare_instances` 按 `scene.skin_of(mesh_node)` 填 `joint_base` 并上传本帧关节矩阵（溢出报错不静默截断） |
| `crates/r3e-runtime/src/app.rs` | `bind_asset_skins`（静止姿态绑关节，按 `node_index` 对齐）、`log_skin_probe`（CPU 复算蒙皮质心 / 最大偏差，做无头验收） |
| `crates/r3e-asset/examples/skin_probe.rs` | 口径探针：同一帧分别用 `bind_to_world⁻¹` 与静止姿态逆矩阵做 CPU 蒙皮，对比顶点位移，作为「逆绑定取静止姿态」的证据 |

### 14.2 关键口径（后续不得回退）

1. **顶点空间约定**：资产层把顶点烘焙到「资产世界空间」（实例变换之前）。绑定姿态存的是
   **网格局部空间**的关节矩阵 `L_rest = X_rest⁻¹ · B_rest`，每帧
   `M_i = X⁻¹ · B_now_i · L_rest_i⁻¹`，着色器 `world = X · Σ w_i M_i p`。
   直接用 `X⁻¹ · B_now · B_rest⁻¹` 会让实例平移在静止姿态被抵消（网格钉在原点），这条是踩过的坑。
2. **逆绑定矩阵取「静止姿态」而非 `cluster.bind_to_world`**：`skin_probe` 实测该老虎资产
   两者不一致 —— 用 `bind_to_world⁻¹` 时动画停在第 0 帧仍有 1018/1018 顶点偏移（max 0.6715），
   用导入位姿逆矩阵时同帧偏移为 0。`bind_to_world` 仅作元数据保留。
3. **静止姿态必须等于 P3 画面**：`max_deviation()` 在未推进动画时应≈0，否则说明逆绑定矩阵口径错。
4. **绑定时机**：必须在场景节点建好、**动画推进之前**绑定（`spawn_asset_anim` 之后、首帧
   `update_animations` 之前），否则逆绑定矩阵吃到动画位姿，模型会整体扭曲。
5. **权重归一化在资产层做掉**：ufbx 的 cluster weight 不保证和为 1；同时每顶点只保留最大的 4 个
   权重并重新归一，多余权重丢弃时 `warn` 一次。
6. **关节矩阵槽位上限**：单帧关节矩阵总槽位 `MAX_JOINT_MATRICES = 4096`（256 KiB storage）；
   多蒙皮实例按 `joint_base` 顺排，超出直接报错，不允许静默截断成错形变。
7. **非蒙皮网格零成本**：内置网格与无 skin 的资产顶点权重全 0，着色器提前 return，
   不读 storage buffer，也不占槽位。
8. **CPU 探针是唯一无头验收手段**：窗口里肉眼难判断四肢是否真的形变，`log_skin_probe`
   用同一套关节矩阵在 CPU 上重算蒙皮质心与最大偏差，配合骨骼位移量交叉验证。

### 14.3 验收记录

`cargo test --workspace` 全绿（core 9 / asset 1 / render 3 / app 10）；
`cargo build --release` exit=0，零 warning。

| 验证项 | 结果 |
| --- | --- |
| 老虎样本导入 | `蒙皮 tirger/skin#0：37 个关节 / 3084 顶点带权重，绑定到网格节点 diaojingbaihu` |
| 4 s 动画运行 | 骨骼最大位移 0.3175（`Bone04`）；蒙皮质心 `(-0.0046,0.6364,0.1883) → (-0.0164,0.7700,0.2178)`，位移 0.1374（量值随播放相位浮动，多次运行 0.14–0.16） |
| 静止姿态偏差 | 绑定时不推进动画，`max_deviation()` 的 ≈0 断言放在单元测试（静止 / 整体平移 / 整体缩放三种情形均 <1e-5）；运行期探针打印的是「相对基准帧」的偏差（首帧 1.37），不是静止偏差 |
| 实例平移 [2.5,0,0] | 质心 x 从 -0.004 变为 2.4962，位移量误差 <0.01，且仍在形变（位移 0.2380）→ 平移不被蒙皮吞掉 |
| 权重自洽性单测 | 每顶点权重和 = 1（±1e-3）、关节下标 < 关节数、至少一个顶点带权重 |
| 顶点/实例布局单测 | 顶点 stride 56、`3/4` 号为 `Uint16x4 / Float32x4`；实例 stride 96、`joint_base` 在 location 10 |
| 内置网格回归 | `cube/sphere/plane/cylinder` 权重全 0，走非蒙皮分支，画面与 P3 逐像素一致 |
| 口径探针 `skin_probe` | 老虎样本每顶点最多 2 个权重（1=482 / 2=536）；`bind_to_world` 口径在第 0 帧就整体偏移（max 0.6715），静止姿态口径同帧 0.0000 |

### 14.4 尚未做（P4 范围外）

- **多套蒙皮 / 每网格多 skin**：目前一网格一蒙皮实例，`MeshAsset.skin` 只存一个槽位。
- **双四元数蒙皮（DQS）**：现在是 LBS，关节大角度扭转时会有糖纸效应。
- **GPU 侧蒙皮（compute skinning）**：关节矩阵在 CPU 求解后上传，顶点量大时可改 compute。
- **动画混合 / 状态机**：cross-fade 与脚本状态机已在阶段三 C 落地（见第 16 章）；分层 mask、additive 早前已补，层内相位锁与相位同步组（错步偏移 / 跨层对齐）见第 20、21 章。
- **表情 / morph target**：glTF 已支持（扩展三十六 + 三十七：逐顶点位置 / 可选法线 / 可选切线增量、扩展三十九建的机制、扩展四十一把每实例上限抬到 12 个形状，B4 再抬到 64 个（16 组 × 4，权重与序号在 storage）、权重不夹、默认不归一化；
  表情互斥组由扩展三十八补上，组内权重之和 > 1 时在渲染层等比压回 1；扩展四十补上**逐实例形状掩码**，
  同一 glTF 网格的多个实例可以各挑一套形状子集（掩码只做取舍、不改权重），见 ARCHITECTURE §4.20 / §5.28）；
  **FBX 的 blend shape 仍不导入**——`import_fbx` 里显式留空集，所以 FBX 模型的行为与
  扩展三十五一致。**互斥组与形状掩码都只来自场景 / 脚本配置，glTF 文件里没有这两项信息**。
  **形状增量数据仍逐网格一份**：想给同一模型换一套完全不同的形状，只能换网格（掩码只能关，不能换内容）。

## 15. 阶段三 A（AABB + 视锥剔除 + 两个小尾巴）实施现状

A 阶段的目标是「让外部资产也拥有包围盒」，它同时是阴影、剔除、物理三件事的公共前置。

### 15.1 落地的内容

| 位置 | 内容 |
| --- | --- |
| `crates/r3e-core/src/aabb.rs` | 新增 `Aabb`（`min/max`、`EMPTY`、`new/from_points/from_center_half/union/expand/transformed/inflate_relative/half_extents/size/center/is_empty`） |
| `crates/r3e-core/src/frustum.rs` | 新增 `Frustum`（`from_view_projection`、`planes`、`contains_point`、`intersects_aabb`，正负顶点测试） |
| `crates/r3e-core/src/mesh.rs` | `MeshData::aabb()` / `aabb_box()`；`MeshProvider` 新增 `mesh_aabb(key) -> Option<Aabb>`（默认 `None`） |
| `crates/r3e-render/src/renderer/mesh_cache.rs` | `MeshCache.bounds`（`HashMap<MeshRef, Option<Aabb>>`）+ `bounds()`；`prepare_instances` 里先过视锥再分配实例/关节槽位；`SKIN_CULL_MARGIN = 0.25`；`RenderStats` 增 `culled / cull_missing_bounds` |
| `crates/r3e-physics/src/lib.rs` | `ColliderDesc::infer_with / from_node_with(node, bounds)`，`half_extents_from` 用真实 AABB × scale 推导 |
| `crates/r3e-runtime/src/app.rs` | 资产库改为 `Rc<RefCell<Arc<AssetLibrary>>>`（可就地换库）；`refresh_assets_from_json` 比较 `assets` 声明后按需重导；`collect_asset_specs(scene, scene_path, cli)` 支持 `--assets-root`；启动/收尾打印剔除统计 |
| `crates/r3e-app/src/main.rs` | `--assets-root DIR` 解析与 USAGE |
| `crates/r3e-asset/src/lib.rs` | `mesh_aabb` 直接返回导入时算好的 AABB（零拷贝） |

### 15.2 关键口径（后续不得回退）

1. **fail-open 优先于剔除**：`mesh_aabb` 返回 `None` 时一律照画，并把计数堆到 `cull_missing_bounds`。
   剔除是优化，不能让物件因为"不知道多大"而消失。
2. **AABB 变换走角点**：`Aabb::transformed` 变换 8 个角点后重取包围盒。用「中心点 + 半尺寸 × scale」
   在带旋转的物件上会低估，表现为贴边时物件突然消失。
3. **蒙皮必须留余量**：AABB 是静止姿态的，形变会越界；`SKIN_CULL_MARGIN` 是相对外扩（按尺寸比例），
   不用固定值，避免大小模型余量失衡。
4. **局部 vs 世界不可混用**：`MeshProvider::mesh_aabb` 给的是**局部**空间；`MeshAsset.aabb_*`（资产层）
   给的是**资产世界空间**（导入时烘焙）。混用会让物件被放大的 `X` 二次缩放。
5. **热重载比较的是声明而非文件**：`asset_spec_eq` 逐字段比较路径、transform、`spawn`、`anim`
   参数。只改物件时不动资产库，避免重复解析几百 MB FBX、也避免打断播放进度与物理体。
6. **换库后必须重新补挂**：资产库换了，`MeshRef::Asset` 句柄全部失效，`rebuild_hook` 里按新声明重建
   资产节点与动画实例，并调 `renderer.set_asset_library`。

### 15.3 验收记录

`cargo build --release` exit=0；`cargo test --release` 全绿（36 个用例 / 0 失败）。

| 验证项 | 结果 |
| --- | --- |
| 视锥单测 | 正前可见、背后剔除、远平面外剔除、侧向剔除、跨界保留、空盒永不可见（共 6 例） |
| AABB 单测 | `union` / `transform` / `inflate` / `from_points` / 空盒语义（共 5 例） |
| 物理单测 | `infer_with_uses_mesh_aabb_instead_of_unit_cube`（AABB 参与推导）、`infer_without_bounds_falls_back_to_scale_half`（缺 AABB 退 `scale×0.5`） |
| `--assets-root` | 场景写 `models/tirger.fbx` 相对路径：不传 root 报 FileNotFound；传 `--assets-root` 后导入 1 资产 / spawn 1 节点 / GPU 上传成功，首帧 `可见 3 / 绘制 2 / 剔除 1 / 缺包围盒 0` |
| 场景热重载（assets 未变） | `资产节点已随场景重建补挂: 1 个`，**无**「assets 段已变更」日志 → 未重导资产 |
| 场景热重载（assets 已变） | `场景 assets 段已变更，重新导入资产库: 1 个资产` → 补挂 2 个节点，收尾 `可见 4 / 绘制 3 / 剔除 1 / 缺包围盒 0` |
| 缺包围盒计数 | 全程 `0`，说明资产层 AABB 已喂到渲染器 |
| 物理碰撞体尺寸（资产） | 场景用 `"mesh": "asset:<fbx>#0"` 引用资产并声明 `physics.body=dynamic`，从 y=5 落到地面后静止于 `y=0.9309`——即该网格 AABB 的半高；若仍按旧口径 `scale × 0.5` 会停在 `y≈0.5`。同时日志 `物理已绑定 1 个场景刚体`，验证 `BodyDesc::from_node_with` 走到了真实 AABB 分支 |
| 剔除随物件移动收敛 | 同一探针首帧资产位于 y=5（相机构图上方）时 `剔除 1`，落地后 `剔除 0`，说明剔除每帧按当前 `world` 矩阵重算，不是启动时的一次性判定 |

### 15.4 尚未做（A 阶段范围外）

- **遮挡剔除 / 层级剔除**：逐实例测试，深层次结构下父节点包围盒无法代表整棵子树。
- **剔除与阴影共用**：阴影 pass 尚未存在，届时需要单独一套以光源为视点的视锥（或复用阴影相机）。
- **碰撞体形状**：仍是盒/球/胶囊的近似，不做凸包与网格碰撞。

## 16. 阶段三 C（动画交叉淡入 + 脚本状态机）实施现状

C 阶段解决的是「切片段会跳」这个观感问题：`set_anim_clip` 原地重绑后时间归零，跨片段位姿差异直接体现为一帧突变。
现在多了一条 `set_anim_clip_fade` 路径，在 `duration` 秒内把旧片段的姿态平滑让位给新片段。

### 16.1 落地的内容

| 位置 | 内容 |
| --- | --- |
| `crates/r3e-core/src/anim.rs` | `NO_TRACK = u32::MAX`；`wrap_time(t, duration, looping)`（与时间轴取模同源）；`blend_transform(a, b, w)`（位置/缩放 lerp、旋转 slerp）；`AnimFade{clip, time, speed, looping, tracks, elapsed, duration}` + `weight()`（smoothstep）；`AnimInstance` 加 `fade: Option<AnimFade>`、`cross_fade(clip, duration)`、`fade_weight()`、`fade_source()`，`advance()` 里同步推进旧片段与 `elapsed`，到点自动 `fade = None` |
| `crates/r3e-core/src/scene.rs` | `update_animations` 改为「按绑定取新旧两路采样 + 加权混合」；`find_anim_clip` 抽出复用；新增 `set_anim_clip_fade / anim_fade_weight / anim_fade_source`；`set_anim_clip` 保持硬切语义 |
| `crates/r3e-script/src/api.rs` | 新增 `set_anim_clip_fade(实例, 片段, 秒)` / `anim_fade(实例)` / `anim_fade_from(实例)` |
| `crates/r3e-runtime/src/app.rs` | `log_anim_probe` 输出 `fade=旧片段→新片段 xx%` 或 `fade=无` |
| `scripts/anim_state.rhai` | 三态演示（idle / run / atk）：按住左键跑、点击左键攻击、攻击播完回落待机，全部带 0.15–0.25s 淡入 |
| `scripts/anim_demo.rhai` | 轮播改用 `set_anim_clip_fade(…, 0.35)`，过渡期间打印权重曲线 |

### 16.2 关键口径（后续不得回退）

1. **过渡期间只有一套骨架**：旧片段只提供采样值，不额外驱动一份节点树；关节矩阵/蒙皮那条链路一行未改，
   因此不会出现"双重蒙皮"或缺一张关节矩阵。
2. **权重曲线必须两端慢**：用 `smoothstep` 而非线性，是让切换起点/终点的速度连续；线性权重在
   切片段那一帧和结束那一帧仍有可见的速度突变，等于把"跳位姿"换成"跳速度"。
3. **旋转必须 slerp**：`Quat::lerp` 在夹角接近 180° 时长度塌缩、归一化后方向不可控；混合永远走 `slerp`。
4. **旧片段时间独立推进**：`AnimFade` 冻结 `time/speed/looping`，过渡期间不跟随 `set_anim_speed` 等外部改动，
   否则旧片段会在半途变速，混合结果是两个都不像。
5. **缺轨道靠 `NO_TRACK` 而不是补零**：新片段没有的轨道要由旧片段继续喂，写 `u32::MAX` 标记；
   若用 0 号轨道顶替，角色会长出别人的肢体动作。
6. **零时长等价硬切**：`duration <= 0` 直接走 `set_clip`；这条保证了既有场景 JSON 与旧脚本行为不变。
7. **状态机不进引擎**：状态判定、优先级（先按的时间片）、攻击播完回落全部在脚本里按帧重算。
   引擎只提供"带过渡的切片段"这一个原子操作，脚本热重载后状态自然从当前输入重建，不留脏状态。
8. **打不断的长动作要脚本自己管**：引擎不阻止过渡中再次 `cross_fade`（会按当前混合状态重建过渡），
   是否需要"攻击期间忽略移动输入"属于逻辑，由脚本判定。

### 16.3 验收记录

`cargo build --workspace` exit=0；`cargo test --workspace` 39 passed / 0 failed（其中 `r3e-core` 23 例，含新增 3 例）。

| 验证项 | 结果 |
| --- | --- |
| `cross_fade_blends_two_clips_then_settles` | 过渡中节点位置落在两片段采样值之间；`fade` 到点归 `None`，之后姿态只由新片段决定 |
| `zero_duration_is_hard_cut` | `duration=0` 时 `fade=None`，第一帧即为新片段姿态 |
| `keeps_old_track_when_new_clip_lacks_it` | 新片段缺该轨道时节点仍按旧片段推进（实测 3.25 而非绑定姿态），过渡结束后停在旧片段末姿态 |
| 权重曲线（`anim_demo.rhai` + `--run-seconds 8`） | 日志逐帧打印 `过渡中 idle_loop → atk：2%…99%`，8 秒内完成 3 次切换，收尾探针 `fade=无` |
| 三态状态机（`anim_state.rhai` + `--run-seconds 4`） | 脚本载入无报错，无输入时稳定停留 `idle_loop`（`t=1.903/2.100s`），未误触发 run/atk |
| 蒙皮未回归 | 收尾探针 `蒙皮质心位移 0.4565`、`最大偏差 1.5304`、`可见 44 / 绘制 44 / 剔除 0 / 缺包围盒 0`，与 A 阶段一致 |

### 16.4 尚未做（C 阶段范围外）

- **分层 / mask 混合**：无 upper-body 遮罩，无法「下半身跑 + 上半身攻击」。
- **additive 叠加**：无叠加层，呼吸、受击抖动这类增量动画只能当完整片段播。
- ~~**同步组与相位对齐**~~：已由扩展四十六 / 四十七解决（层内相位锁 + 错步偏移 + 跨层对齐，见第 20、21 章）；仍未做的是**相位偏移随参数变化的曲线**（需要第二个混合轴）。
- ~~**样本自带播放速率 / 循环标志**~~：已由扩展四十八解决（`ClipPlayback` 下放到每一路片段，见第 22 章）；仍未做的是**速率随参数区间变化**（同一条片段在参数轴不同区间要不同步频，需按参数区间配多份样本）。
- **状态机 DSL**：状态转移仍写在 Rhai 里，没有引擎侧的 transition 表或条件图。

---

## 17. 阶段三 D（方向光阴影贴图）实施现状

### 17.1 落地的内容

| 层 | 变更 |
| --- | --- |
| `r3e-core` | `ShadowSettings`（`enabled` / `size` / `ortho_size` / `bias` / `normal_bias` / `distance` / `strength`）挂在 `Light::shadow`；`sanitized()` 统一夹值；`Light::shadow_view_projection(center, radius)` 生成正交光源相机（右乘 + DirectX 深度 0..1，与主相机同套约定） |
| 场景 JSON | `light` 段新增可选 `shadow` 对象，字段与结构体同名；不写则用默认值（**默认开启**，2048²，正交范围按场景包围球自适应） |
| `r3e-render` | 新增 `Depth32Float` 阴影纹理 + `sampler_comparison`；`ShadowUniform`（矩阵 + 纹素 + bias + 启用位 + 法线偏移 + 强度）；阴影 pass 专用 `ShadowPassUniform` 与独立 pipeline layout；`prepare_shadow` 拟合相机并写 uniform；`render` 先跑深度 pass 再跑主 pass；`RenderStats.shadow_draws` |
| 着色器 | `vs_shadow`（含 LBS 蒙皮，形变后的网格投出跟随姿势的影子）、`shadow_factor`（3×3 PCF + 法线偏移 + 越界按受光 + 强度 `mix`）；主片段里只让直接光被遮挡，环境光不衰减 |
| `r3e-script` | `set_shadow(bool)` / `shadow_enabled() -> bool` / `set_shadow_strength(f64)` / `set_shadow_size(int)` / `set_shadow_extent(f64)` |
| 演示 | `assets/scene_shadow.json`（地面 + 高柱 + 方块 + 球 + 圆柱，五物件四种网格）+ `scripts/shadow_demo.rhai`（光源绕 Y 轴扫动、强度呼吸、右键切阴影） |

### 17.2 关键口径（后续不得回退）

1. **阴影 pass 的布局必须与主 pass 分离**：主 pass 的 `group3` 里绑着阴影贴图本身，
   若阴影 pass 复用同一个 pipeline layout，wgpu 会判定「同一张纹理在同 pass 内既写入又采样」而 panic
   （实测报错：`A RenderPass ... has a texture that is both written and sampled`）。
   因此阴影 pass 用独立 layout（group0/1/2 占位 + `group3@binding3 = ShadowPassUniform`）。
2. **布局里每个 bind group 都必须在 pass 内被 `set_bind_group`**，哪怕着色器根本不引用它——
   wgpu 校验的是 pipeline layout 而非着色器实际使用。踩坑记录：先是报 index 0 未绑，补完后报 index 3 未绑。
3. **深度图不能原地 resize**：`size` 变化必须重建纹理 + 视图 + 比较采样器绑定组（`prepare_shadow` 内完成）。
4. **只有直接光乘阴影系数**，环境光项不乘；否则阴影区变纯黑、暗部层次全丢。
5. **三维场景取不到包围盒时不得让阴影失效**：`radius <= 1e-4` 时退回 1.0，宁可精度差也不出 NaN 矩阵。
6. **越界一律按受光**（UV 出 [0,1] 或 `ndc.z > 1` 返回 1.0）：阴影正交范围小于视锥时，
   视锥外的物件不能出现硬边黑块——表现为「影子边界被一刀切断」，比没有影子更难排查。
7. **场景默认开启阴影**：语义变化要写进文档（`light.shadow` 缺省即开启），需要旧观感请显式 `enabled:false`。

### 17.3 验收记录（2026-10-24）

| 项 | 方法 | 结果 |
| --- | --- | --- |
| 编译 | `cargo build --workspace` | 通过，无 warning |
| 单测 | `cargo test --workspace` | 43 passed / 0 failed（core 27、physics 12、render 3、asset 1） |
| 阴影真的在画 | `--run-seconds 6` 起止探针 | `阴影通道：draw call 4 / 主通道实例 5`（5 物件按网格合批成 4 组） |
| 关闭即归零 | 同一场景 `shadow.enabled = false` 跑一遍 | 探针 `draw call 0`，且截图确认地面无任何投影 |
| 目视（开） | 窗口运行 9s 后截屏 | 柱子、方块、球在一致方向上有边缘清晰的投影 |
| 目视（关） | 同上参数，仅关阴影 | 地面干净、无投影残留（纯光照渐变） |
| 逐帧重渲 | `shadow_demo.rhai` 光源绕 Y 轴旋转 | 影子随时间扫动，说明光源矩阵每帧重算并写入 |

### 17.4 尚未做（D 阶段范围外）

- **点光 / 聚光阴影**：只支持单方向光；无立方体阴影、无聚光透视阴影。
- **级联阴影（CSM）**：无远近分级，正交范围覆盖整个场景时远景纹素密度随场景尺寸下降。
- **软阴影 / VSM / 接触硬化**：仅 3×3 PCF，无可变半影、无接触硬化。
- **多光源与阴影图集**：单张深度图，一个方向光。
- **半透明与自发光投影**：深度 pass 不区分材质，透明物件也会投实影。

---

## 18. 统一资产流水线（AIR）：单一存储格式 + 分级分层输出（S0–S5 已落地）

> 状态：**S0–S5 全部落地**（2026-10-25）。目标是把「引擎内存储的 3D 资产」收敛成
> **唯一一种格式**，并让「输出到虚拟世界」的过程**逐层分工**，而不是每条支路自己解释数据。

### 18.1 一句话结论

| 层 | 只认什么 | 不认什么 |
| --- | --- | --- |
| 导入层（`r3e-asset`） | 输入：`.fbx` / `.glb` / `.gltf` | 输出给下游的一律是 AIR（`AssetEntry`） |
| 存储层（`r3e-core::AssetEntry`） | **AIR 一种格式**，落盘/内存都只有它 | 不再有「FBX 资产」「glb 资产」之分 |
| 输出层（`MeshProvider` 分层） | 只问 `mesh_data / mesh_aabb / mesh_parts` | 不问数据是谁生成的 |
| 消费层（render / physics / script） | `MeshData` 顶点、索引、分区、AABB | `MeshRef::Builtin` 之类的来源判断（已被守卫测试禁止） |

### 18.2 AIR 不变量（`r3e-core::air`）

所有导入器都必须产出满足下列条件的网格，`finalize_mesh()` / `importer::audit_entry()` 在
**每次导入末尾**统一校验（默认只告警、不拦截，批量导入不会被一条坏数据卡住）：

1. 坐标系：**+Y up、+Z front、右手系**；
2. 正面：**逆时针（CCW）**；镜像/负行列式变换必须自动翻转绕序；
3. 索引：`u32` 三角列表，长度是 3 的倍数，且全部落在顶点范围内；
4. 法线：单位长度、无 NaN；
5. UV：无 NaN（缺失时补零，不做猜测）；
6. 蒙皮：每顶点权重 ≤ 4 个，和为 1（`compact_skinning` 负责裁剪并重新归一化）；
7. 分区：`material_parts` 连续覆盖全部三角形，无空洞、无越界；
8. AABB：与顶点实际范围一致、非空；
9. 确定性：同一文件导入两次，顶点/索引/分区逐字节一致。

### 18.3 单份归一化工具箱

`r3e-core::air::normalize`（唯一实现，禁止各导入器各写一套）：

`to_engine_axes` / `bake_transform` / `flip_winding` / `recalc_normals` /
`ensure_indices` / `strip→triangles` / `fan→triangles` / `compact_skinning` /
`weld_vertices` / `finalize_mesh`

FBX（ufbx）与 glTF 在各自结尾都调用同一批函数——这就是「同模型换格式，结果不变」的物理基础。

### 18.4 导入器注册表

`r3e_asset::importer::ImporterRegistry` 按扩展名分派（大小写不敏感）：

| 扩展名 | 导入器 | 备注 |
| --- | --- | --- |
| `.fbx` | `import_fbx`（ufbx） | 角点拆分、烘焙动画、P4 蒙皮 |
| `.glb` | `import_glb`（gltf） | 二进制容器，贴图从 BIN 块解码 |
| `.gltf` | `import_gltf`（gltf） | JSON + 外部 `.bin` / 图片 |
| 其它 | 显式报错 | 不静默跳过，错误信息列出支持的扩展名 |

新增格式只需实现 `AssetImporter { extensions, import }` 并注册，**下游零改动**。

### 18.5 输出侧分级分层

```
MeshRef ──▶ LayeredProvider ──┬─▶ AssetLibrary（外部资产，AIR）
                              └─▶ ProceduralProvider（内置图元，同样产出 AIR）
                                        │
                                        ▼
                       MeshData / MeshParts / AABB（唯一形态）
                              │                     │
                              ▼                     ▼
                    r3e-render::MeshCache    r3e-physics（几何推断碰撞体）
```

- 内置图元已从渲染层迁到 `r3e-core::procedural`，`MeshCache` 里**只剩一条** `ensure` 路径；
- 物理不再按 `MeshRef` 猜形状，而是 `infer_shape(&MeshData)` 按顶点分布判定
  球 / 圆柱（轴向 Y）/ 长方体，半尺寸取 AABB × scale —— 外部导入的球形道具也能滚；
- 脚本层拿到的是同一份 AIR，`--dump-asset` 的审计段对任何格式输出同一套结论。

### 18.6 验收矩阵

| 测试 | 位置 | 锁死什么 |
| --- | --- | --- |
| `procedural_primitives_satisfy_air` | `r3e-core` | 内置图元本身就是合法 AIR |
| `gltf_and_glb_yield_the_same_air` | `r3e-asset/tests` | 同模型换容器，AIR 逐字段一致 |
| `import_is_deterministic_and_audited` | `r3e-asset/tests` | 导入确定 + 不变量 0 违规 |
| `shape_inference_reads_geometry_not_source` | `r3e-physics` | 形状只看几何、平移不影响判定 |
| `render/physics/app_layer_has_no_source_branch` | `r3e-render/tests` | 源码中不得出现来源分支 |
| `upload_path_is_single` | `r3e-render/tests` | `MeshCache::ensure` 只走统一 provider |

`cargo test --workspace`：**85 passed / 0 failed**（core 48、asset 6+3、physics 13+8、render 3+4）。

### 18.7 glb 已知限制（明示）

- 不支持 **Draco / meshopt** 压缩几何、**KTX2 / basis** 压缩贴图（需预转普通 PNG/JPEG 或 glTF）；
- 不支持多套 UV、`KHR_materials_*` 扩展材质；morph target（形态键）自扩展三十六支持——读 `primitives[].targets` 的
  `POSITION` 与可选 `NORMAL` / `TANGENT`（切线扩展三十七），按声明顺序成为形状 0..n，超 12 个截断（`MAX_MORPH_TARGETS` = `MORPH_WEIGHT_GROUPS × 4` = 12），权重由场景 / 脚本给；
- 形变影响位置 / 法线 / 切线三条通道；缺 `TANGENT` 目标的资产在表里对应 3 个 `f32` 恒 0（读出来加了个零向量，不改变画面）；
- 动画走 glTF 采样器原始关键帧（不做贝塞尔重采样），与 FBX 的「ufbx 烘焙」路径在极端插值下可能有细微差异；
- glTF 的右手 `-Z front` 会在导入时镜像到引擎 `+Z front`，并自动翻转绕序；镜像贴图 UV 不做额外翻转。

---

## 19. 混合空间的资产侧口径（扩展四十五）

1D / 2D 混合空间本身**不进资产文件**：样本只是「片段名 + 参数坐标」，片段名走实例的片段表解析
（`find_anim_clip`），坐标由脚本按设计摆。因此：

- **不新增场景 JSON 字段**：`assets/*.json` 一行未改，老场景载入后行为逐位不变；
- **片段必须已在资产里**：`add_anim_layer_blend_sample` 解析不到的片段被拒（`drop` 计数），
  不会把名字挂进空间里等以后再来——避免"样本在、片段没导入"这种半残状态；
- **坐标是设计数据不是资产数据**：同一份 FBX 被两套角色复用时，走 / 跑的阈值不同属玩法调参，
  由脚本（或后续的编辑器面板）决定，换模型不用改资产；
- **1D 的 `y` 一律归零**：脚本写一维样本时第二个分量被忽略，读回也不保留，防止一维空间里混进二维数据；
- **样本数上限 32 / 空间**（`MAX_BLEND_SAMPLES`，扩展四十九从 16 抬高）：超限的样本被拒并计 `drop`，
  与形变 64 形状的硬上限同一思路；三维的「八向 × 三档」= 24 落在余量里，再往上建议分图而不是继续抬；
- **`--dump-asset` 不涉及**：审计段只描述几何 / 材质 / 动画轨道，混合空间是运行时层，与资产审计无关。

真机取证与 API 表见 `README.md` §29；core 契约见 `docs/ARCHITECTURE.md` §4.21，探针见 §8.32。

---

## 20. 相位锁与资产时长的关系（扩展四十六）

层内相位锁（`LayerSync::Phase`）不改资产，但把**片段时长**从"决定自己走到哪"提拔成"决定自己怎么跟层对齐"，
因此导入侧的时长口径就变得可感知：

- **时长取自资产轨道**：`duration()` 取层内最长片段的原始轨道时长，导入时不做四舍五入，相位与采样时间用同一基准，
  故 `phase × duration` 与层时间完全一致；
- **循环片段的首尾差**：源资产若首帧与末帧姿态不同（漏做闭环），相位锁下短片段回绕更频繁，
  跳变会更明显——这是资产问题，锁只负责对齐、不负责补间；
- **不同帧率的片段可混挂**：0.8 s 的跑与 2.1 s 的待机常来自两批烘焙参数，相位锁按各自时长独立回绕，
  不需要把两条轨道重烘成同一长度；
- **不做重采样**：相位锁只选"从哪一帧采"，与 §18 的「不做贝塞尔重采样」一致，资产字节不变；
- **零字段新增**：场景 JSON 的 `anim_layers` 未加字段，`sync` 只从脚本 API 与编辑器 RPC patch 进入。

`--dump-asset` 仍不涉及：锁是运行时状态，审计段只报轨道时长，不报相位策略。

真机取证与 API 表见 `README.md` §30；core 契约见 `docs/ARCHITECTURE.md` §4.22，探针见 §8.33。

---

## 21. 错步偏移与跨层对齐对资产的要求（扩展四十七）

相位同步组（`LayerClip.phase_offset` + `AnimLayer.sync_source`）同样不改资产，但把两件事推到资产侧：

- **片段必须首尾闭环**：错步偏移让某一路从相位的任意位置起采（本例 `+0.5` 就是半周期），来源帧若没闭环，
  错步会把"接缝"直接摆到画面上——比同相采样更容易看见，交付前请确认该片段第一帧 ≈ 最后一帧；
- **偏移是相位量、不是秒数**：`+0.25` 在 0.8 s 的跑片段上是 0.2 s，在 2.1 s 的待机上是 0.525 s。
  想让"左右脚固定错 0.2 s"，要靠**片段时长相同**或直接调偏移值，引擎不会替你换算；
- **跨层对齐要求两层时间轴同族**：`sync_source` 只搬相位、不动各层自己的 `speed` 与片段时长，
  上下半身若一条是 30 fps 烘焙、一条是 24 fps，对齐后步频仍按各自时长走，观感差要看资产帧率而不是锁；
- **循环片段与层相位同时回绕**：挂了源层后本层相位不再参与采样，但层时间仍按自己的 `sample_time()` 走，
  所以 `anim_time` 的回绕时刻与采样回绕时刻可以不同（探针里 `t` 不单调就是这个原因）；
- **零字段新增**：场景 JSON 的 `anim_layers` / `anim_layer_clips` 仍未加字段，`phaseOffset` 与 `syncSource`
  只从脚本 API 与编辑器 RPC patch 进入，既有资产文件不需要改。

`--dump-asset` 仍不涉及：偏移与相位源都是运行时状态，审计段只报轨道时长，不报相位策略。

真机取证与 API 表见 `README.md` §31；core 契约见 `docs/ARCHITECTURE.md` §4.23，探针见 §8.34。

---

## 22. 片段自带播放速率与循环标志对资产的要求（扩展四十八）

播放参数（`LayerClip.playback`）同样不改资产字节，但把三件事推到资产侧：

- **循环片段的首尾差会被放大**：`speed > 1.0` 让回绕更频繁，2× 的 0.8 s 跑片段每 0.4 s 回一次接缝；
  末帧与首帧姿态不闭环的资产，提速后接缝出现频率翻倍——这是资产问题，播放参数只负责"走多快"；
- **非循环要"停在末帧也好看"**：`looping = false` 且层时间超过 `时长 / speed` 后，该路定格在末帧。
  若片段末帧是过渡中间态（比如抬腿未落地），画面会悬在那里——要么把末帧做成可停的姿势，要么配 `fade` 收掉；
- **速率是倍数、不是秒**：`2.0` 在 2.1 s 的待机上是 1.05 s 一轮、在 0.8 s 的跑上是 0.4 s 一轮。
  想让两条片段"同频"，用 `2.1 / 0.8 ≈ 2.625` 这类相对速率去配，引擎不会替你把两条轨道重烘成同一长度；
- **倒放与定格看的是同一批关键帧**：`speed < 0` 按 `rem_euclid` 折回区间、`speed == 0` 钉在首帧，
  都不做姿态镜像或重采样（与 §18 的「不做贝塞尔重采样」一致），资产仍按正序烘焙即可；
- **相位锁下这些参数不生效**：开了 `LayerSync::Phase` 的层，每路时间由 `相位 × 时长` 唯一决定，
  播放参数只留在状态里（回显照旧），要变速得关锁或调层 `speed`；
- **零字段新增**：场景 JSON 的 `anim_layers` / `anim_layer_clips` 仍未加字段，`speed` / `looping`
  只从脚本 API 与编辑器 RPC patch 的 `clip_speed` / `clip_looping` 进入，既有资产文件不需要改。

`--dump-asset` 仍不涉及：播放参数是运行时状态，审计段只报轨道时长，不报播放策略。

真机取证与 API 表见 `README.md` §32；core 契约见 `docs/ARCHITECTURE.md` §4.24，探针见 §8.35。

---

## 23. 三维混合空间对资产的要求（扩展四十九）

三维混合空间（`BlendDim::Volumetric3D`）把第三根参数轴（典型是速度档）做进同一张图，资产侧的口径是
"**片段还是那些片段，但姿态覆盖面变成了三维**"：

- **零字段新增**：场景 JSON 的 `anim_layers` / `anim_layer_clips` 仍未加字段，三维空间只从脚本
  `set_anim_layer_blend_3d` / `add_anim_layer_blend_sample_3d` 与场景门面进入，既有资产文件一行不改；
- **至少四条不共面的姿态才有插值**：四个不共面样本撑起一个四面体（探针里 `tet=1`），参数落在里面按重心插值。
  只给三条、或给的样本全在同一平面（例如 "三档速度但方向只做正前" 的六个样本仍落在 `x-z` 平面上），
  引擎**不硬剖**，退成"最近样本拿 1.0"（`tet=0` 在 `anim_layer_blend` 回显里一眼可见）——
  要平滑就得把方向铺开，四向 / 八向都比单向前进好；
- **同一片段可以占多个顶点**：权重按片段名合并，所以「跑」可以同时摆在 `(1,0,0)` 与 `(0,0,1)`，
  不需要为了两个坐标各烘一条一模一样的轨道；合并后该路权重可达 0.6（探针内部点即 `run_loop=0.60`），
  故这条片段的**首尾闭环要求比 2D 更高**——半周期以上都在它身上；
- **量纲不归一，坐标由脚本换算**：`move.x` / `move.y` 是输入轴（-1..1），`speed` 是玩法速度（0..2 之类），
  三者量纲不同，引擎只做几何插值、不做各轴缩放。想让"速度轴的影响强一点"，就自己把样本的 `z` 坐标拉开，
  而不是指望引擎按轴归一；
- **24 个样本 = 八向 × 三档**：「八向移动 × 三档速度」正好 24，落在 32 的余量里。
  若要的是「八向 × 五档」（40 条）就该拆成两张图（按档分段）而不是继续抬上限——
  四面体数随样本数最坏 `O(n²)`，剖分开销会先于内存成为瓶颈；
- **越界是钳制不是外插**：参数推到样本凸包外（如 `x=1.49`），权重钳在最近的凸包面上，`v` 仍回显原值。
  所以资产侧不需要额外摆"极限位"样本来防外插；
- **不影响既有 1D / 2D 图**：同一二进制跑原有的 1D / 2D 脚本，权重与越界钳制逐行不变（§29 的表照旧对上），
  已交付的 2D 混合资产不需要重摆样本。

`--dump-asset` 仍不涉及：混合空间是运行时层，审计段只报几何 / 材质 / 轨道。

真机取证与 API 表见 `README.md` §33；core 契约见 `docs/ARCHITECTURE.md` §4.25，探针见 §8.36。

---

## 24. 加法层多路份额的资产口径（扩展五十）

扩展五十纠正的是**加法层里多路份额的含义**：份额不再是「姿态的几成」，而是「**增量的几成**」。
这条改动不动任何资产字节，但决定了「同一批片段该怎么摆放才管用」：

- **零字段新增、零 API 新增**：场景 JSON 的 `anim_layers` / `anim_layer_clips` 仍未加字段，
  混合空间与加法层全部从既有脚本 API（`add_anim_layer_additive` / `add_anim_layer_clip` /
  `set_anim_layer_blend_2d` / `add_anim_layer_blend_sample` / `set_anim_layer_blend_value`）进入，
  既有资产文件一行不改；
- **加法片段的首帧就是零增量点**：增量仍以**片段首帧**为参考（与 §23 同口径）。首帧必须是「中性位」——
  若首帧本身就抬手 / 半蹲，那份偏差会被整段当成增量带上，份额一缩放就走形。这条在老口径下同样成立，
  本次只是把它的后果讲清：加法层里的份额是**各自增量的份数**，参考姿态错位的代价会按份额摊到每一路；
- **反向动作可以直接挂同一层做抵消**：两路「左倾 / 右倾」按半份相加会**回到基姿态**（旋转增量互抵），
  不必在 DCC 里先烘一条「抵消后的中间姿态」。这正是旧口径做不到的（旧口径给出的是半幅的单边倾斜）；
  缩放同理走比值连乘，`0.5 × 放大 2× + 0.5 × 缩小 2×` 回到 1；
- **没被选中的路不背锅**：零权重与缺轨道的路**不进分母**，资产里多挂几条「备用路」不会凭空稀释画面，
  只在该路被空间分到份额时才参与；但**被选中之后**它的增量就是实打实的部分，不存在「权重小可以乱做」；
- **位置项与旧口径数值一致**：位置是线性累加，老项目里靠加法层做位移偏移的资产不需要重烘；
- **单路口是零算术快路径**：一路加法层的资产结果与扩展四十九之前逐位相同，单路资产不必回归；
- **覆盖层不受影响**：覆盖层多路仍是姿态加权平均（那是它的正确语义），§19 / §23 的混合空间样本摆法照旧，
  已交付的 2D / 3D 混合资产不需要重摆；
- **同一片段可占多个样本**（与 §23 同口径）：份额按名合并，闭环要求依旧；加法层里合并值越大，
  该片段的增量占比越高，首尾不闭环的接缝也就越显眼。

`--dump-asset` 仍不涉及：份额语义是运行时层，审计段只报几何 / 材质 / 轨道。

真机取证与 API 表见 `README.md` §34；core 契约见 `docs/ARCHITECTURE.md` §4.26，探针见 §8.37。

---

## 25. 剖分缓存对资产的要求（扩展五十一）

扩展五十一改的是**剖分什么时候算**（样本改动只置脏标记、下一帧或显式提交时才重剖），
输入输出的样本表、参数轴、权重结果一字未变。对资产方的实际含义：

- **零字段新增、零资产改动**：场景 JSON 的 `anim_layers` / `anim_layer_clips` 没加字段，
  剖分缓存纯粹是运行时层的调度策略，**已交付的 1D / 2D / 3D 混合资产不需要任何改动**；
- **样本摆法照旧**：§19 的四角 2D、§23 的八向 × 三档速度仍然是推荐摆法；
  缓存不改变「凸包外钳到最近样本」和「权重按片段名合并」这两条口径；
- **批量铺样本不再付 N 次重建**：编辑器里一次拖 12 个格子，旧版付 12 次重剖，
  现在只在最后提交一次 —— 这是给**编辑器 / 策划工具**省的时间，运行时播放不受益；
- **但重剖本身的代价没降**：提交时仍是整表重剖（没有 Bowyer–Watson 增量插入），
  所以「一次塞 32 个样本」依旧是一次 32 点剖分的开销。样本量优先按 §23 的
  「八向 × 三档 = 24，别硬顶到 32」来摆；
- **样本表别在每帧抖动**：脏标记是粗粒度的，任何一次 `add_sample` 都会让整表重剖。
  把「拖样本」做成连续每帧改一次（比如拖拽时逐帧 add/clear），会把延迟提交的收益全吃掉 ——
  拖拽中只改参数（`set_anim_layer_blend_value`）、松手时再落样本；
- **首尾闭环要求不变**：剖分缓存不影响采样语义，§19 / §23 / §24 对片段闭环、
  首帧中性位的要求照旧，缓存不会替你掩盖接缝。

`--dump-asset` 仍不涉及：剖分缓存是运行时层的调度，审计段只报几何 / 材质 / 轨道。

真机取证与 API 表见 `README.md` §35；core 契约见 `docs/ARCHITECTURE.md` §4.27，探针见 §8.38。

## 26. 样本速率对资产的要求（扩展五十二）

扩展五十二让每个混合样本自带播放速率，层时间推进 = 层 `speed` × 各样本速率按当前份额的加权平均。
它改的是**层时间走多快**，不是姿态怎么混。对资产方的实际含义：

- **零字段新增**：场景 JSON 的 `anim_layers` / `anim_layer_clips` / `anim_layer_blend_samples`
  都没加字段，速率是脚本里 `set_anim_layer_blend_sample_speed` 下发的运行时量，
  `--dump-asset` 的审计段也不报它 —— **已交付的混合资产不改一行**；
- **想做出「步频连续」，靠的是多摆样本**：一档速度一个样本（如 `walk@0` 速率 `1.0`、
  `jog@0.5` 速率 `1.35`、`run@1` 速率 `1.7`），参数连续变化时份额与倍率一起连动。
  只有一个「走」一个「跑」时，中间只能靠姿态插值，步频仍是两端速率的线性平均，脚容易在中间段滑；
- **各样本按同一节奏基准制作**：倍率是整层时间缩放，所以几份动作的「一步多久」要能对得上——
  一份本身偏快的动作再叠 `1.7` 会被推得明显发飘。基准周期取最长那份（最慢动作）比较稳，
  其余的速率往 `1.0` 以上抬；
- **速率不补步幅**：倍率只推时间，不缩放位移与根运动量。动作变快而角色移动速度没跟上时，
  滑步由调用方（移动逻辑 / 根运动）承担，引擎不会替你配平；
- **分段变速就多挂样本**：速率是「一个样本一个标量」，不是关于参数的曲线。要做「慢走 → 快走 → 跑」
  三段不同斜率，就在轴上多摆一个样本并单独给速率，别指望单份样本自带曲线；
- **改速率不触发重剖**：`set_sample_speed` 只改样本的 `speed` 字段，不动参数轴、不动样本位置，
  所以剖分脏标记不置位 —— 编辑器里反复调速率是**免费**的（对比：`add_sample` 会置脏）；
  但反过来，运行时每帧调它也不算「免费动画」，倍率变了层时间推进速度当帧就变，姿态会跳相位；
- **非循环片段会被「更快停住」**：`looping = false` 的样本叠上大于 `1.0` 的倍率后更早到末帧并停住，
  一次性动作（挥砍 / 受击）别指望靠倍率做慢放，慢放请把速率调到 `1.0` 以下；
- **与相位锁可以同层用**：倍率作用于整层时间轴，不破坏「相位 × 本片段时长」的相对对齐，
  所以开了相位锁仍然能加速（这一条与 §24 / §32 的逐路 `playback.speed` 不同，后者在相位锁下不生效）；
- **首帧口径不变**：速率默认 `1.0`，不调新 API 的层与扩展五十一逐位一致；样本速率不会让首帧偏离
  中性位，§19 / §23 / §24 / §25 的闭环与首帧要求照旧。

真机取证与 API 表见 `README.md` §36；core 契约见 `docs/ARCHITECTURE.md` §4.28，探针见 §8.39。

## 27. 增量剖分对资产的要求（扩展五十三）

扩展五十三改的还是**剖分什么时候算、算多少**：一次提交只插新增样本，不再整表重铺。
它不碰采样语义、不碰字段、不碰资产文件。对资产方的实际含义：

- **零字段新增、零资产改动**：`anim_layer_blend_samples` 的 schema 一个字没变，增量现场是运行时私有状态，
  `--dump-asset` 的审计段照旧只报几何 / 材质 / 轨道 —— 已交付的 1D / 2D / 3D 混合资产不改一行；
- **省的是「装配期反复加点」**：编辑器里一点点往外铺样本时，第 5 个点只付 1 个点的钱（§25 里
  「一次塞 32 个样本仍是一次 32 点剖分」那条不变，这里说的是 4 个 → 5 个 → 6 个这种分批情形）；
- **成批导入不吃这个红利**：一次性灌 32 个样本仍等于一次 32 点剖分的开销，因为提交点只有一个；
  想省就按批提交（每批后显式 `build_anim_layer_blend`），与 §25 的建议一致；
- **删样本没有增量**：`clear_samples` 直接作废现场，删单个样本仍是「删 + 整表重剖」。
  资产侧结论：**装好再删再装**这种来回折腾的编辑流程，成本回落到扩展五十一水平；要反复试就整体重铺；
- **省成本不影响结果**：同一组样本无论走整表还是续算，剖出来的三角形 / 四面体与权重逐位相同
  （core 按 `to_bits()` 钉住）。所以资产不需要为「增量」准备两套数值口径，也不需要重烘基线；
- **首帧口径不变**：脏标记机制原封不动（`add_sample*` 置脏、首帧或显式提交时结算），
  不调新 API 的层与扩展五十二逐位一致，§19 / §23 / §24 / §25 / §26 的闭环、首帧与速率要求照旧；
- **成本可见但不自动告警**：`anim_layer_blend_build_stats` 能读到 `inc=` / `full=` 累计次数，
  发现 `full` 一直涨（每次都赶上超级图形失效）就该查样本是不是越铺越往外扩 ——
  超级图形的边长带 `1.0` 下限（跨度不足 1 时固定为 16 倍），所以在 `±1` 的盒内怎么加点都不作废，
  一旦把范围撑出这个盒、中心跟着挪，老现场就作废一次。想让分批装配吃到红利，先把大致范围铺开再往里补点。

真机取证与 API 表见 `README.md` §37；core 契约见 `docs/ARCHITECTURE.md` §4.29，探针见 §8.40。

---

## 28. AIR 规范现状基线与未来扩展 TODO（含粒子特效数据契约预留）

> 状态：**本章是待办与现状登记，不是已落地设计**。§28.1 只陈述实测现状；§28.2–§28.6
> 全部为**未实现**的计划项，落地前不得被当成契约引用；§28.4 的 `effects` 段是**草案**，
> 当前代码中不存在该字段。本章不改变 §18–§27 的任何既有结论，也不涉及任何代码改动。

### 28.0 边界声明（先划清，避免范围蔓延）

| 事项 | 归属 | 本章的承诺 |
| --- | --- | --- |
| 粒子 / 特效**运行时**（模拟、着色器、渲染通道、管线） | **由用户单独开发**，不在本仓与 `D:\asset3d` 的实现范围内 | 不设计、不排期、不在 `r3e-render` 里预留运行时骨架 |
| AIR 的**数据契约**（字段、容器、版本、不变量） | 本仓 `r3e-core` / `r3e-asset` 与 `D:\asset3d\src\air.rs` 双镜像 | 只**预留能力位**与写清扩展规则，不实现消费侧 |
| 特效资产的**生产 / 预览 / 编辑器交互** | `D:\asset3d`（插件 + `asset3d-gui` 视口） | 见 `D:\asset3d\docs\fx-particle-preview-todo.md` |

一句话：**AIR 只为特效预留「放得下」的位置与版本策略；特效怎么跑、什么时候跑，由用户自己那套系统决定。**

### 28.1 现状基线（实测口径，非计划）

#### 28.1.1 代码即规范，没有第二份 spec

| 项 | 现状 |
| --- | --- |
| 唯一权威定义 | 两份 Rust 结构体：插件侧 `D:\asset3d\src\air.rs`、引擎镜像 `r3e-asset/src/air_import.rs`（**不是共享 crate**，各自维护） |
| 独立规范文件 | **不存在**：无 `spec` / JSON Schema / IDL / `.proto` |
| 版本机制 | `AIR_VERSION = 1`；`check_header()` 两道硬闸门：`format != "air"` → `Invalid`，`air_version != 1` → `UnsupportedVersion`（`r3e-asset/src/air_import.rs:665-680`） |
| 兼容策略 | **没有**"忽略未知结构 / 向下兼容"的显式策略。serde 默认忽略未知字段只是语言行为，**不是契约**，也没有测试锁定 |
| 推论 | 字段增删的唯一安全路径是「加可选字段 + 不升版本」或「升 `AIR_VERSION = 2` 并两侧同批改」，无第三条（§28.2.1） |

#### 28.1.2 双容器：`.air.json` 与 `.air.bin`

| 容器 | 生产者 | 消费者 | 形态 |
| --- | --- | --- | --- |
| AIR JSON（`.air.json`） | `encode_json()` | `parse_json_doc()` | pretty 序列化，几何为浮点文本数组 |
| AIRB（`.air.bin`） | `encode()` | `parse_airb()` | 头部 20 字节（magic `AIRB` / version / meta_len / blob_len）+ JSON 元数据 + 平铺几何 blob |

- 分派方式是**内容嗅探**而非扩展名：`looks_like_airb()` / `looks_like_air_json()` / `parse_bytes()`，
  由测试 `parse_bytes_dispatches_by_content_not_extension` 锁定；文件改名不影响加载。
- AIRB 的 blob 分段为定长原始数组（f32/u32/u16），**无压缩、无量化**；`material_parts` / `aabb_*` 等元数据仍留在 JSON。

#### 28.1.3 顶层 `AirDoc` 14 字段

| # | 字段 | 类型 | 必填 | 备注 |
| --- | --- | --- | --- | --- |
| 1 | `format` | `String` | 是 | 固定 `"air"`，格式自证 |
| 2 | `air_version` | `u32` | 是 | 当前 `1`，硬闸门 |
| 3 | `generator` | `String` | 是 | 无枚举约束 |
| 4 | `source` | `AirSource` | 是 | 源文件溯源 |
| 5 | `units` | `AirUnits` | 是 | 坐标系与单位随数据走 |
| 6 | `nodes` | `Vec<AirNode>` | 可选 | `#[serde(default)]` |
| 7 | `meshes` | `Vec<AirMesh>` | 可选 | 同上 |
| 8 | `materials` | `Vec<AirMaterial>` | 可选 | 同上 |
| 9 | `textures` | `Vec<AirTexture>` | 可选 | 同上 |
| 10 | `skins` | `Vec<AirSkin>` | 可选 | 同上 |
| 11 | `animations` | `Vec<AirAnimation>` | 可选 | 同上 |
| 12 | `stats` | `AirStats` | 插件可选 / **引擎必填** | 引擎侧无 `default` |
| 13 | `issues` | `Vec<String>` | 可选 | 非阻断告警 |
| 14 | `errors` | `Vec<String>` | 可选 | **阻断级**；插件有、引擎镜像**无此字段**（§28.1.6 #1） |

#### 28.1.4 轨道属性是硬白名单

- `TrackProperty` 仅 `translation` / `rotation` / `scale` 三个变体；`parse()` 对非法值直接报错，
  且「一条轨道只驱动一个属性」是硬约束。
- 后果（现状，不是缺陷清单）：**没有材质 / 灯光 / 相机 / 着色器参数的动画通道**；
  任何"参数化动画"（含特效参数动画）当前都无处安放。

#### 28.1.5 12 条不变量的覆盖度

| 档位 | 条数 | 具体条目 |
| --- | --- | --- |
| **完整**（有校验实现 + 有测试） | 4 | 4 法线单位、5 索引、7 蒙皮、9 分区（分区仅引擎侧查） |
| **部分**（校验了一部分语义） | 2 | 6 UV（只查有限性，「uv0 必须存在」无实现）、10 AABB（只查有限性与 `min <= max`，不与重算值比对） |
| **仅约定 / 只有工具** | 6 | 1 坐标、2 顶点空间、3 绕序、8 材质、11 命名、12 确定性（有 `mesh_fingerprint` 但无闸门） |

校验强度分三层，**层与层之间不重叠**：

1. `r3e-core` 侧：当前**只告警不拦截**（源码注明「待 S2 完成后升级为强制闸门」，该升级**未做**，见 AIR-T06）；
2. 引擎加载器 `validate_doc()`：返回 `Result`，严重问题直接 `Err(AirLoadError::Invalid)` 拒载；
3. 插件 `validate()`：问题分流 `issues` / `errors`，`errors` 非空则**拒绝写盘**。

插件 `validate()` **不查** `material_parts` 覆盖性、材质下标、贴图下标、`skin.joints` 越界 ——
即存在「插件自检通过、引擎拒载」的合法产出路径（见 AIR-T09）。

#### 28.1.6 双仓字段漂移 10 项

| # | 漂移项 | 插件（`D:\asset3d\src\air.rs`） | 引擎镜像（`r3e-asset/src/air_import.rs`） | 实际影响 |
| --- | --- | --- | --- | --- |
| 1 | `AirDoc.errors` | 有 | **无** | 插件认定的阻断问题，引擎静默忽略 |
| 2 | `AirMaterial` 扩展贴图（normal / roughness / occlusion） | **无** | 有 | 插件**永远导不出**这三张，只有手写 JSON 才可能生效 |
| 3 | `AirTrack.interpolation` | 有（`linear` 默认不写） | **无** | `step` 语义在引擎侧丢失，恒按线性采样 |
| 4 | `AirMesh.material_parts` | 无 `default`（缺失即解析失败） | 有 `default` | 引擎能读精简 AIR，插件不行 |
| 5 | `AirTexture.mime_type` | 无 `default` | 有 `default` | 插件对缺字段更严格 |
| 6 | `AirDoc.stats` | 有 `default` | 无 `default` | 插件可导出无统计的 AIR，引擎会拒 |
| 7 | `AirNode.skin` | 有定义 | 有定义但 `convert_nodes()` 不映射 | 节点级骨骼表引用加载后丢弃 |
| 8 | 顶点空间注释口径 | 「节点局部空间」 | 「顶点已是世界空间」 | **文档级冲突**，实现按插件口径 |
| 9 | 校验覆盖面 | 不查 parts / 材质下标 / 贴图下标 / skin 越界 | 查得更全 | 见 §28.1.5 末段 |
| 10 | AIRB 解析严格度 | `Result<String>`，校验较少 | `AirLoadError` 枚举，10 类负例 | 引擎侧负例覆盖更全 |

两侧**一致**可放心依赖的部分：`AirUnits` / `AirSource` / `AirNode`（除 `skin` 映射）/ `AirMesh` 其余字段 /
`AirSkin` / `AirAnimation` / `AirStats` / AIRB 头布局。

#### 28.1.7 消费方必须知道的三处口径冲突

| # | 冲突 | 现状结论 |
| --- | --- | --- |
| 1 | 顶点空间：插件注释说「节点局部空间」，引擎加载器注释说「世界空间」 | 以**节点局部空间**为准，世界变换由 `parent` 链 TRS 累乘；引擎注释为滞后描述（AIR-T07 待修） |
| 2 | `errors` 字段：插件写、引擎不读 | 引擎侧只能看到 `issues` |
| 3 | `interpolation`：插件写、引擎不读 | 含 `step` 轨道的 AIR 在引擎侧表现为线性插值 |

#### 28.1.8 单位/轴向与片段命名契约（2026-12-26 落地，G1–G3）

> GreatSword 合并动作包实测：`units` 声明 `meters_per_unit=1.0 / +Y / +Z`，实际是源空间厘米 +Z-up；
> 生成器把换算烘焙进了 node0（`scale=0.01` + 绕 X -90°），所以**节点层级、动画局部 TRS、逆绑定矩阵
> 经节点链已是引擎约定（m / +Y up / +Z front），只有网格顶点 / 法线 / morph / AABB 仍停在源空间**。
> 引擎不再假装 `units` 可信，由 `r3e-asset/src/air_normalize.rs` 自检 + 按需校正。

**单位 / 轴向校正（`air_normalize::analyze` → `to_asset_entry` 按计划转换，`AirDoc` 原数据不改）**

| 判定 | 规则 | 行为 |
| --- | --- | --- |
| 声明是否可信 | `units` 与包自带 `source.native_*` 自洽（尺度比在 0.1..10 且轴向一致） | 视为可信，**不做任何变换**（`NormalizeMode::None`） |
| 声明冲突时的范围 | 看骨架绑定世界 AABB 与网格 AABB 各自最长轴：骨架 Y-up + 网格 Z-up → 只转网格；两侧都 Z-up → 两侧同乘变换；两侧都已 Y-up / 混杂 → 不猜 | `GeometryOnly` / `SkeletonAndGeometry` / `None + 告警` |
| 变换内容 | 源 `+Z` up 取 `S:(x,y,z)→(x,z,-y)×native_unit_meters`；几何 = 顶点 / 法线 / 切线 / morph / AABB，骨架 = 节点 TRS / 动画平移与旋转 / IBM / collider tail | 校正后再校验网格与骨架 AABB 各轴尺寸比在 10 倍内，不自洽则放弃并告警 |
| 缺元数据 / 不支持轴向 | `source.native_unit_meters` / `native_up_axis` 缺失或非 `+Y`/`+Z` | 保持原值 + `log::warn`，不阻塞加载 |
| 加载期日志 | 判定错标并校正、或放弃校正时 | `log::warn!("AIR ... 单位/轴向 ...")` |

- 校正**不按绝对身高裁定**（只看声明冲突 + 几何/骨架自身自洽），避免误伤大/小体型角色。
- 校正后本包实测：身高 1.825 m、`thigh_l` 在 +X、`Common_Walk_Loop (2)` 根位移 +Z 2.217 m；
  网格 AABB `x[-0.992,0.844] / y[-0.0004,2.299] / z[-0.911,0.282]`（含大剑网格），骨架 AABB `x±0.674 / y[0,1.655] / z[-0.119,0.096]`。

**资源前缀（G2）**

- 资产动画实例前缀统一走 `r3e-runtime/src/asset_stem.rs::asset_display_stem`：`Path::file_stem` 后再剥掉
  AIR 容器残留的 `.air` 尾巴 → `assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin` 的前缀是
  `WeaponMaster_GreatSword`（不再是 `WeaponMaster_GreatSword.air`）。节点动画、材质 / 颜色 / UV / 可见性 /
  强度 / 相机动画全部同口径；`.fbx` / `.glb` / 已干净的 `.air` 名字不受影响。

**规范动作片段 ID（G3，`r3e-core/src/anim_canonical.rs`）**

- 脚本 `set_anim_clip` / `find_anim_clip` 仍按 `<实例前缀>/<簇内片段名>` 查表，但簇内片段名支持三级解析：
  1. 原始片段名忽略大小写精确匹配（`GreatSword_Common_Run_Loop`、`GreatSword_Walk (2)` 照旧直达）；
  2. 规范名：候选剥掉末尾 ` (n)` 重复后缀与首个 `_` 前的动作集前缀（`GreatSword_Common_Run_Loop` → `Common_Run_Loop`），
     与查询忽略大小写比较 → 脚本写 `Common_Run_Loop` / `Strafe_Walk_F` / `Equip` 即命中；
  3. 后缀回退（仅多 token 查询）：候选以 `_<查询名>` 结尾，覆盖 `WeaponMaster_LongSword_Common_Run_Loop` 这类前缀含下划线的包。
- 多候选消歧：查询自带 ` (n)` 先按同序号副本匹配；否则优先无 ` (n)` 的基础名；仍多义（多个基础名 / 多个同序号副本）返回 `None`——不猜。
- 单 token 查询不做后缀回退，避免 `Idle` 误中 `Common_Idle`；`anim_clips(prefix)` 返回的仍是原始片段名列表。

**审计工具（`cargo run -p r3e-asset --example air_pack_audit -- <file> [--strict] [--no-expected]`）**

- 输出：单位判定与校正模式、网格/骨架 AABB、片段数（基础 / ` (n)` 副本 / Root 独占 / 根位移统计 / 根旋转数量）、
  115 规范动作覆盖、骨架关键路径、问题清单（`air_pack::audit_doc`）。
- `--strict`：单位声明错标未生效、覆盖缺失 / 超出、骨架关键路径缺失均以退出码 1 失败（CI 用）；
  默认只报告，退出码 0。`--no-expected` 关闭 GreatSword 115 清单覆盖检查。
- 本包基线：`192（115 + 77）`、覆盖 `115/115`、Root 独占 38、基础名带水平根位移 35、副本带水平根位移 64 /
  水平零位移 13（完全静止 9）、根旋转非 0 片段 10、骨架关键路径 OK、单位错标（`GeometryOnly`，`0.01`，`ZUpToYUp`）。

#### 28.1.9 动作元数据通道（`notifies[]` / `motions[]`，2026-12-26 落地，G4 / AIR-T01；2026-12-28 事件驱动接入）

> `notifies` 已在实际使用：GreatSword 动作包 `assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin`
> 的 192 个动画（115 规范片段 + 77 个 ` (2)` 变体）共写入 235 条 notify，可用
> `E:\anim-editor` 打开 AIR、在 Notify 轨道可视化编辑后导出 `.air.bin` 回写（同一文件在
> `E:\anim-editor\assets\anim\GreatSword\` 有副本）。旧包省略字段即空。
> 实现：`r3e-asset/src/air_types.rs`（`AirAnimationNotify` + `absorb_animation_notifies`）、
> `r3e-asset/src/air_metadata.rs`（校验 + 镜像）、`r3e-runtime/src/asset_air_events.rs`
> （notify → 场景事件表）。

**AIR 可选通知数组（不进 `AirTrack`，沿用 §28.2.1 四条规则）**

| 位置 | 字段 | 校验 / 语义 |
| --- | --- | --- |
| `animations[].notifies[]`（asset3d / anim-editor 实际写出位置） | `time`（秒）· `end_time?`（秒，引擎当前按瞬时事件只取 `time`）· `name`（事件名）· `category?`（编辑器分组）· `payload?`（任意 JSON，字符串原样、其余序列化为字符串）· `once_per_loop?`（循环片段每轮触发标记） | 解析期（`parse_json_doc` / `parse_airb` 在 `validate_doc` 之前）由 `AirDoc::absorb_animation_notifies()` 并入顶层 `notifies[]`：`clip = animations[].name`，按 `(clip 忽略大小写, time 差 <1e-4, name)` 去重，幂等；随后与顶层条目走同一套校验（`time ∈ [0, 片段时长]`、`name` 非空），越界直接拒载 |
| 顶层 `notifies[]`（引擎/资产侧统一表示） | `clip`（所属片段，原始名或 canonical）· `time`（秒）· `name`（事件名）· `payload?`（字符串） | `clip` 能解析到本包某个片段（多义不猜）；`time ∈ [0, 片段时长]`（容差 1 ms）；`name` 非空 |
| `motions[]`（仍为预留） | `clip` · `space`（`entity_forward` / `entity_world` / `root_local`）· `unit`（固定 `meter`）· `duration`（秒 >0）· `total?`（米）· `max_speed?`（米/秒）· `loop_safe?`（bool）· `cancel_policy?`（`freeze` / `complete` / `decay`）· `samples[{t, d:[x,y,z]}]` | `clip` 同上；枚举 / 单位合法；`total` / `max_speed` 有限非负；`samples` ≥2 点、`t` 严格递增且 ≤ `duration`、`d` 三分量有限 |

**转换与运行期落点**

- `AirDoc` 校验通过后，`to_asset_entry` 把两者镜像进 `AssetExtensions.anim_notifies` / `anim_motions`
  （`AnimNotifyClip` / `AnimMotionClip`；`clip` 保留 AIR 原始片段名；其余扩展字段 `Default`）。
  `motions` 只落数据、不驱动位移（位移执行留给 P3 / 消费方）。
- `spawn_asset_anim` 生成实例事件表：手写 `assets[].anim.events` 优先，再追加 AIR notify
  自动事件——**覆盖资产内全部片段**（事件 `clip` 锁原始片段名，后续 `set_anim_clip` 切片段照样响），
  帧号 = `round(time × fps)`，`fps` 取 `assets[].anim.fps`（缺省 30，D21 FP2=A）；
  同片段同帧同名不重复入表。`assets[].anim.clip` 也支持 canonical 动作 ID。
- 脚本侧每帧通过 `anim_events()` 读取上一帧推进产生的事件快照；事件按**片段动画时间**触发，
  动态动画速率（`motion_step` 输出的 `anim_rate_hint` / `set_anim_speed`）会按比例改变墙钟到达时间。
- `r3e-read` / `r3e-read-gui` 的「场景配置一览」直接读取 AIR 头元数据（`.air.bin` 取 AIRB 头
  JSON 的 `air` 段；`.air.json` 直接解析）汇总 `animations[].notifies` / 顶层 `notifies` 的事件名与条数，
  不依赖场景 JSON 手写事件。
- `air_pack_audit` 输出 `notify / motions` 计数；本包当前为 `235 / 0`（192 个动画）。
- 离线示例（P3，2026-12-26）：`r3e_asset::air_pack::derive_motions` 从 ` (2)` Root 副本的根平移轨
  按资产单位/轴向（`source.native_unit_meters` / `native_up_axis`）换算为米 / Y-up，派生
  `motions[]` 同 schema 的样例（`space = root_local`、`unit = meter`、`loop_safe = false`、
  `cancel_policy = freeze`）；`air_pack_audit --motions-out <path>` 可写出 pretty JSON。
  本包 77 条 ` (2)` 全部有根平移采样（示例：`GreatSword_Dodge_B (2)`，duration 1.350 s、
  total 5.527 m、max_speed 8.15 m/s、82 采样点）。**只验证数据链路，不接运行时、不驱动位移**
  （位移执行仍归消费方 / M3 位移执行层，遵守 F07）。

### 28.2 AIR 侧未来扩展 TODO

#### 28.2.1 先定规则：v1 的能力位策略

在任何新段落地之前，扩展必须同时满足下面四条，否则一律按 `AIR_VERSION = 2` 处理：

1. **只加可选字段**：新字段必须 `Option` 或带 `#[serde(default)]`，空值不序列化（`skip_serializing_if`）；
2. **顶层独立数组**：新能力走 `AirDoc` 顶层新数组（如 `notifies` / `curves` / `effects`），
   **不修改** `AirMesh` / `AirAnimation` / `AirTrack` 的既有结构签名 —— 老数据逐字节可读是硬要求；
3. **未消费即忽略**：v1 消费方读到含新段的文件，必须表现为「没有该能力」，不得报错。
   当前 serde 默认行为满足这一点，但**没有测试锁定**，需补一条兼容用例（AIR-T05 附带）；
4. **双镜像同批改**：插件与引擎镜像必须在同一次变更里改，禁止单侧先落（这正是 §28.1.6 十项漂移的成因）。

#### 28.2.2 TODO 清单

> 状态列全部为**未做**。优先级：P0 = 阻塞后续契约工作，P1 = 影响一致性，P2 = 可选优化。

| 编号 | 条目 | 方案要点 | 前置依赖 | 优先级 | 状态 |
| --- | --- | --- | --- | --- | --- |
| AIR-T01 | 动画事件 / notify | 顶层新增独立数组（`notifies`），按「片段名 + 时间 + 名称 + 载荷」登记；不进 `AirTrack`，避免破坏「一轨一属性」；同时兼容 asset3d / anim-editor 的 `animations[].notifies[]`（解析期并入顶层） | 28.2.1 四条规则 | P1 | 已落地（引擎读取 / 校验 / 镜像 / runtime 自动事件 / anim-editor 可视化编辑 / reader 摘要，见 §28.1.9）；GreatSword 动作包已写入 192 片段 235 条 notify |
| AIR-T02 | 插值曲线 / 切线 | 要么给 `AirTrack` 加可选切线段，要么新增 `curves` 段；当前 `CUBICSPLINE` 在导入期被**丢弃并降级 `linear`** | AIR-T05 #3（`interpolation` 漂移先收敛） | P2 | 未做 |
| AIR-T03 | 特效数据契约预留（`effects` 段） | 只定义**静态描述**的字段与版本规则（草案见 §28.4），不定义运行时；v1 消费方忽略该段 | Q3 拍板（§28.5） | P0（本章重点） | 未做 |
| AIR-T04 | morph targets / blend shapes | **明确留给 v2**：当前引擎转换处显式 `MorphSet::default()` 留空，容器无字段 | `AIR_VERSION = 2` | P2 | 未做（有意不做） |
| AIR-T05 | 双仓漂移收敛 | 逐项裁决 §28.1.6 十项：`errors`（删或镜像）、三张扩展贴图（补插件或删引擎字段）、`interpolation`（补引擎或删插件）、三处 serde 宽松度对齐；附带补「未知字段忽略」兼容测试 | 无 | P0 | 未做 |
| AIR-T06 | 不变量校验升级：告警 → 闸门 | 兑现「S2 完成后升级为强制闸门」的承诺；至少把索引 / 蒙皮 / 分区三类从告警升为可配置阻断 | AIR-T09 | P1 | 未做 |
| AIR-T07 | 顶点空间口径统一 | 修 `r3e-asset/src/air_import.rs` 世界空间注释，并把「顶点在节点局部空间」写进消费方约束；不改数据语义 | 无 | P1 | 未做 |
| AIR-T08 | 不变量 8（材质）与 11（节点名唯一）补实现 | 前者给 `AirIssueKind` 补材质类别并校验索引范围；后者在导入期做去重追加后缀 | 无 | P2 | 未做 |
| AIR-T09 | 插件校验补位 | 插件 `validate()` 补 `material_parts` 覆盖性、材质 / 贴图下标、`skin.joints` 越界，消除「插件过检、引擎拒载」的产出路径 | 无 | P0 | 未做 |
| AIR-T10 | 扩展贴图通道定性 | 二选一：插件补 normal / roughness / occlusion 导出，或从引擎镜像删掉这三个字段；**长期双口径比缺功能更危险** | AIR-T05 | P1 | 未做 |
| AIR-T11 | AIR 定义收敛为单一源 | 把结构体收敛到 `r3e-core`，插件改为依赖（或代码生成），从根上消除双镜像 | AIR-T05 完成后 | P2 | 未做 |

### 28.3 粒子特效现状（实测，决定「AIR 要不要管」）

| 项 | 实测值 | 含义 |
| --- | --- | --- |
| 资产 | `assets\fx` 下 **86 个 `.T3D`**，577.3 MB，UE5 **Niagara 的 T3D 文本对象图**（109 070 个对象块） | 是「结构清单」，不是可回放的模拟数据 |
| 可读部分 | 537 个 emitter、6 733 个去重常量参数名、17 个材质引用、4 类渲染器（Sprite 323 / Mesh 151 / Ribbon 65 / Light 2）、曲线 1 010 + 805 组 | 拓扑、模块栈、参数**名**、材质路径、部分曲线 |
| 数值负载 | 59 403 条 pin 默认值中纯数值仅 **128 条（0.22%）**；曲线键 Time+Value 完整率 **31%** | 出生率、寿命、速度、尺寸等**核心数值缺失** |
| 编码 | 73 个 UTF-16LE（带 BOM）+ 13 个 UTF-8 | 读取入口**必须先做 BOM / 空字节率嗅探**，按扩展名解码必失 |
| 引擎侧运行时 | `particle` / `niagara` / `billboard` / `vfx` 全库**零命中**；`r3e-render` 12 682 行只有 pbr/postfx/ssao/shadow/instancing/terrain/text/ui 等；无 `.T3D` 导入器 | 粒子这块**可复用代码为 0** |
| 预览侧 | `D:\asset3d` 视口为自有 wgpu 22 渲染器（`gfx.rs` 1 441 行，5 条管线） | 可加**第 6 条**粒子管线，插入点：3D pass 内「网格之后、叠加层之前」，alpha 混合 + 深度测试开 / 深度写入关 |

结论（对 AIR 的直接含义）：**特效的障碍在数据侧不在渲染侧**，且运行时明确归用户自己的系统。
因此 AIR 现在能且只能做一件事：**把「数据长什么样」预留好**，一旦数据源被补齐就能进 AIR，不必再改容器与版本策略。

### 28.4 `effects` 段数据契约预留（草案，未实现，不入 v1）

> 明确声明：**当前代码中不存在 `effects` 字段**，本节只是预留形态。落地需 Q3 拍板（§28.5）。

**定位（三条硬边界）**

1. AIR 只承载**静态可导入描述**：系统 / 发射器 / 参数名与默认值 / 曲线 / 材质引用 / 渲染器类型；
2. **不承载运行时状态**：不存粒子池、不存模拟结果、不存 GPU 缓冲布局；
3. **不承载编辑器概念**：Niagara 的模块栈（`ModuleStack`）不进资产，模块名只作为**溯源字符串**可选保留。

**草案字段（顶层新增，可选，空数组不序列化）**

| 层级 | 字段 | 类型 | 语义 | 备注 |
| --- | --- | --- | --- | --- |
| `AirDoc` | `effects` | `Vec<AirEffect>` | 特效系统列表 | 缺省 `[]`；v1 消费方忽略 |
| `AirEffect` | `name` | `String` | 系统名（如 `NS_SwordFx_03`） | 与 §18 命名不变量同口径 |
| | `duration` | `f32` | 系统时长（秒） | 可为 0 表示不定长 |
| | `loop` | `bool` | 是否循环 | 默认 `false` |
| | `emitters` | `Vec<AirEffectEmitter>` | 发射器列表 | 草案不设数量上限 |
| | `parameters` | `Vec<AirEffectParam>` | 系统级参数 | 名称 + 类型 + 默认值 |
| `AirEffectEmitter` | `name` / `renderer` / `material` / `params` / `curves` | — | 名称、渲染器类型（`sprite` / `mesh` / `ribbon` / `light`）、材质**索引**（指向 `materials` / `textures`）、参数、曲线 | 材质走索引而非路径，复用 §18 的引用校验 |
| `AirEffectParam` | `name` / `kind` / `value` | `String` / 枚举 / 变体 | `number` / `bool` / `enum` / `color` / `curve` | **值可缺省**：源数据没值时必须显式缺省，禁止编造默认值 |
| `AirEffectCurve` | `keys` | `Vec<AirEffectKey>` | 曲线关键点 | |
| `AirEffectKey` | `t` / `v` / `interp` | `f32` / `[f32;4]` / `String` | 时间、值、插值（`linear` / `step` / `cubic`） | 可选切线留给 AIR-T02 |

**明确非目标**（写清楚以免后期失控）：不求值顺序、不定义力场语义、不定义 SubUV 网格与朝向对齐、
不定义 GPU 粒子格式与压缩、不定义模块栈与执行图、不承担 `.T3D` → AIR 的转换器（转换器属生产侧）。

**兼容与版本**：`effects` 为可选顶层数组 → 不升 `AIR_VERSION`；一旦要**必填化**或改语义 → `AIR_VERSION = 2`。

### 28.5 待拍板项（决定 AIR 侧动不动、动多少）

| 编号 | 决策点 | 影响 | 当前建议 |
| --- | --- | --- | --- |
| Q1 | `assets\fx` 的 86 个 `.T3D` 是否唯一数据源？能否在 UE 侧再导出**带数值**的中间格式？ | 决定粒子预览能否做「真还原」而非近似 | 先答 Q1，再谈契约细度 |
| Q2 | 是否接受「近似还原」（结构 + 参数名 + 曲线碎片推断默认值）？ | 决定验收标准与工期 | 建议接受，但 UI 必须明示「近似」 |
| Q3 | 特效数据是否进 AIR（新增 `effects` 段 + 双镜像同步 + fixture）？ | 进则必须同批维护两侧契约；不进则走 asset3d 私有格式，**AIR 零改动** | 建议：**先进契约、后进数据**；`effects` 按 §28.4 预留，等 Q1 有答复再补 fixture |
| Q4 | `D:\asset3d` 的 wgpu 22 是否锁定？ | 锁定则「复用 r3e 渲染器」路线的成本结构不变 | 建议锁定，避免跨大版本迁移 |
| Q5 | 预览范围：单 emitter / 整系统合成 / 多系统对比 | 决定 UI 复杂度与模拟批规模（537 个 emitter 全量不现实） | 建议从单系统合成起步 |
| Q6 | 引擎侧是否同步落地特效消费（决定是否顺带定义运行时资产格式） | 决定 AIR 是否需要承载运行时描述 | **本章判定：不需要** —— 运行时归用户自己的系统 |

### 28.6 建议执行顺序（不改代码前提下的排期逻辑）

1. **先拍 Q3**：这一项不定，后续契约工作全是白工；
2. Q3 = 进 AIR 时，**必须先做 AIR-T05 / T07 / T09** —— 契约本身还在漂移时再加新段，等于把 10 项漂移翻倍；
3. 再做 **AIR-T03**：按 §28.4 落字段 + 两侧 fixture（含「v1 消费方忽略 `effects`」的兼容用例）；
4. 运行时与预览分别由用户特效系统与 `D:\asset3d` 推进，AIR 侧不参与实现；
5. `notifies` / `curves`（AIR-T01 / T02）跟随 Q1 的实际数据形态决定是否需要，**不预做**。

### 28.7 取证与口径

- 本章事实来源：本会话两份前置产物（逐字段、逐行号取证，含 5 个源文件的字段扫描与 86 个 `.T3D` 实测）：
  - `AIR v1 规范定义（现状基线）.md`（现状基线、14 字段、12 条不变量、双仓漂移 10 项、三处口径冲突）
  - `fx-preview-feasibility-report.md`（`assets\fx` 清点与数值负载、r3e 粒子运行时待查、asset3d 插入点与路线对比）
- 只读原则：本章仅登记结论，不引用未经实测的数字；所有行号来自上述两份产物的取证记录，若源码变动需重新核对。
- 与既有章节的关系：§18 是 AIR 的**已落地**设计；§19–§27 是各扩展对资产的要求；**本章是「尚未落地的 AIR 扩展」**，三者不得混引。
*（内容由AI生成，仅供参考）*

## 29. Combat 攻击受击判定与命中表现资产（H2/H3/H4 已落地）

### 29.1 目录与加载口径

- 目录：`assets/combat/*.json`（启动时由 `r3e-runtime::combat_templates` 扫描，按文件名排序保证确定性），命中表现引用的粒子资产放在 `assets/combat/fx/*.ron`（H4 示例：`hit_spark.ron` 橙金火花、`block_spark.ron` 青蓝格挡火花、`sword_qi_burst.ron` 紫白剑气爆裂、`sword_qi_trail.ron` 紫白剑气尾迹；音效复用 `assets/audio/` 现有素材）。
- 模板 `id` **必须等于文件名 stem**（如 `greatsword_hero.json` → `"id":"greatsword_hero"`）；不一致 / JSON 非法 / 重复 id 会被跳过并记录 `errors()`，不影响其他模板。
- 模板只读、纯数据；运行态在 `CombatWorld` 内，**不写场景、不进 `StateHash`**；场景重载 `Clear` 丢弃全部运行态（绑定、计时、资源当前值、计数、事件缓存、调试体积），模板保留可再次 `combat_create`。
- 绑定方式：脚本 `combat_create(actor, template)`；actor 名需与场景节点名一致（用于读取节点 transform/channels 与姿态挂点；未绑定 motion 时也能按场景节点快照结算）。

### 29.2 模板 JSON 字段与校验清单

字段定义与校验规则以 `crates/r3e-combat/src/schema.rs` / `validate.rs` 为准（未知字段拒绝、NaN/Inf 拒绝、倍率/资源引用/阶段引用/表长校验）：

| 段 | 关键字段 | 校验 / 缺省口径 |
| --- | --- | --- |
| 顶层 | `schema_version`（=1）、`id`、`phases`、`combo_window_sec`、`affinities`、`fx_profiles`、`element_fx`、`fx_reactions` | `id` 非空且与文件名一致；`phases` 声明后模板内 `phase` 只能引用已声明项；`combo_window_sec` 缺省 `0`（连段恒为第 1 击）；`fx_profiles` 为 `id → 表现档` 映射（≤32 档），每档至少声明 `vfx`/`sfx`/`camera_shake`/`rumble` 之一；`element_fx` 为 `element → {hit_profile?, hurt_profile?}`（≤32 条，键不能为 `*`）；`fx_reactions` 为命中元素组合反应规则表（≤32 条，见 §29.7） |
| `response` | `hitstun`/`blockstun`/`hitstop`/`block_hitstop`/`knockback_speed`/`guard_damage`/`chip_ratio`/`blockable`/`hitstop_scope` | 缺省全 0、`blockable=true`、`hitstop_scope="target"`；攻击者模板为根，hitbox / 目标 hurtbox 可分层覆盖 |
| `guard` | `resource`/`front_only`/`front_arc_deg`/`guard_break_stun`/`reset_guard_on_break`/`regen_delay_sec`/`guard_break_immunity_sec` | 必须引用已声明资源；无 `guard` 配置时 `combat_guard(actor,true)` 被拒绝 |
| `combo_scaling` | `damage_scales`/`hitstun_scales`/`blockstun_scales`/`guard_damage_scales` | 非空且值 > 0、有限；不足按末项取用；缺省 `[1.0]` |
| `resources` | `id`/`max`/`initial`/`min`/`regen_per_sec` | `initial` 缺省 `max`，夹紧 `[min,max]`；id 唯一且被 `cost`/`durability`/`guard` 引用存在 |
| `hurtboxes` | `shape`/`offset`/`rotation_deg`/`attach`/`phase`/`enabled`/`priority`/`multiplier`/`element`/`hitzones`/`stun_resist`/`hitstop_resist`/`guard_damage_taken_scale`/`durability`/`channels`/`tags` | `shape` 支持 `sphere`/`capsule`/`box`；`attach` 为 `root` / `bone:<name>` / `socket:<name>`；缺省倍率 1.0、`enabled=true`、无 `channels` 继承 actor/场景频道；`element` 可选（≤32 字符 token，缺省/`"none"` 视为无属性）；`durability.mode` 为 `absorb`/`threshold` 且引用存在资源 |
| `hitboxes` | `shape`/`offset`/`rotation_deg`/`attach`/`phase`/`action`+`window`/`hit_group`/`max_hits_per_target`/`rehit_interval`/`base_damage`/`damage_type`/`element`/`cost`/`cost_on_block`/`disable_when_depleted`/`tags`/`payload`/`fx` | `window` 与 `action` 成对且 `0 <= start < end`；`base_damage > 0`；`max_hits_per_target >= 1`；`rehit_interval >= 0`；`cost` 引用存在资源；显式 `combat_activate` 可绕过动作窗独立激活；`fx` 为触发类型 → `fx_profiles` 条目 id（键仅限 `hit`/`block`/`guard_break`/`crit`，引用必须存在，模板未配置 `fx` 时静默不触发表现） |

**表现档字段与缺省（H4）**：

| 子块 | 字段 | 缺省 / 校验 |
| --- | --- | --- |
| `vfx` | `effect`、`backend`、`ttl_sec`、`max_active`、`scale`、`tint` | `backend` 缺省 `cpu`（`cpu`/`wgpu`/`mixed`）；`ttl_sec` 缺省 `0.22`（0.02..10，到期销毁，防循环效果堆积）；`max_active` 缺省 `4`（1..64，同档同效果 LRU）；`scale` 缺省 `1.0`（0.05..20）；`tint` 可选 `[r,g,b,a]`（各通道 `0..=2`，省略/`null`=沿用粒子资产初始色；指定时覆盖 emitter 初始色，作为 FX 参数入口按元素/反应着色） |
| `sfx` | `path`、`volume`、`min_dist`、`max_dist`、`max_concurrent`、`cooldown_sec` | `volume` 缺省 `1.0`（0..2）；`min_dist` `1.0`、`max_dist` `30.0`（`max_dist > min_dist`）；`max_concurrent` 缺省 `3`（1..32，音频 key 池槽位数）；`cooldown_sec` 缺省 `0.0`（0..30，窗内同档触发被抑制） |
| `camera_shake` | `trauma`、`duration`、`frequency`、`directional`、`fov_punch` | `trauma` 缺省 `0.3`（0..1）；`duration` `0.18`（0..5）；`frequency` `28.0`（1..120 Hz）；`directional` 缺省 `false`（true 时沿命中法线在相机平面投影方向抖动）；`fov_punch` 缺省 `0.0`（-20..20 度） |
| `rumble` | `low`、`high`、`duration_ms` | `low`/`high` 0..1 且不能同时为 0；`duration_ms` 缺省 `120`（1..5000） |

触发优先级：命中取 `crit`（克制 `affinity_multiplier > 1` 或弱点 `hitzone_multiplier > 1`）优先、否则 `hit`；格挡取 `guard_break`（破防当次）优先、否则 `block`。

**元素组合特效（`element_fx` / `fx_reactions`）**：模板配置了 `element_fx` 或 `fx_reactions` 时，命中路径改走组合管线，按 hitbox 的 `element` 与目标命中 hurtbox 的 `element` 分别产出攻击方侧（`side="hit"`）与受击方侧（`side="hurt"`）表现档，并可命中 `fx_reactions` 追加反应档（`side="reaction"`）；旧模板（两者均缺省）保持单条 `hitbox.fx` 路径，格挡/破防仍走 `hitbox.fx`。`FxCueDto` 新增字段：`side`（`hit`/`hurt`/`reaction`）、`hurt_element`、`relation`、`fx_scale`。详见 §29.7。

### 29.3 示例模板（`assets/combat/`）

| 文件 | 用途 | 要点 |
| --- | --- | --- |
| `greatsword_hero.json` | 玩家侧攻击模板（与 GreatSword 控制器动作对齐） | 武器耐久 `weapon` 100；连招全 13 段均绑定 hitbox：`slash_1..13` 对应动作 `combo_01..13`，统一为 `attach:"bone:ik_hand_r"` 的刀刃盒（`box half_extents [1.324,0.034,0.138]`、`offset [0.728,0,0]`，完整覆盖刀身 `X ∈ [-0.596,2.052]`、`sweep:false`），窗口按 AIR `hit` notify 时刻并适当提前覆盖（`slash_1` `[0.50,0.67)`、`slash_2` `[0.30,0.52)`、`slash_3` `[0.65,0.98)`；后续段如 `slash_4` `[0.98,1.67)`、`combo_07` `[1.06,1.80)` 等，命中几何由随骨骼运动的刀刃盒决定）；旋风 5 个动作均有 root 空间 AOE 盒 hitbox（`whirl_start`/`whirl_end`/`whirl_p1`/`whirl_p2` 单次命中；`whirl_loop` 窗 `[0.05,999)`、`max_hits_per_target=0`、`rehit_interval=0.34` 持续多段命中，`fx.hit=ring_hit`）；头/身 hurtbox 与肉质、火克制；`response` 定义硬直/顿帧/削血/防御条削减；`fx_profiles` 定义 `slash_hit`/`heavy_hit`/`heavy_crit`/`ring_hit`/`block_hit`/`guard_break`（粒子 + 音效 + 震屏 + 手柄震动），全部 hitbox 的 `fx` 均按 `hit`/`block`/`crit`/`guard_break` 接入，命中即产出 combat 击中特效 |
| `sword_qi.json` | GreatSword 远程剑气模板（投射物 actor `qi_root` 绑定） | 仅 `qi_wave` 盒体 hitbox（`box half_extents [0.72,1.18,0.16]`、`offset [0,0,0.05]`、`sweep:false`，贴合 `qi_root` 1.15×2.2×0.2 椭圆波 + `qi_halo`/`qi_core` 视觉包络；冰属性、`max_hits_per_target=1`、`cost` 为空；投射物无需 hurtbox 也无需 mesh 参与判定），`response` 含硬直 0.45 / 顿帧 0.09 / 击退 4.5 / 防御条 30 / 削血 0.25；`fx_profiles` 定义 `qi_hit`/`qi_crit`/`qi_block`/`qi_guard_break`（`sword_qi_burst.ron` + 音效 + 强震屏 + 手柄震动；克制蓝木桩时走 `qi_crit`、格挡/破防走 `qi_block`/`qi_guard_break`） |
| `dummy_default.json` | 默认木桩（default 频道） | 单 body hurtbox，响应默认 |
| `dummy_red.json` | 红频道 + 护盾耐久示例 | body/shield 均 `channels:["red"]`；`shield` 60 点 absorb 护盾，耗尽后 `hurtbox_broken` 且命中转 body；`combo_scaling` 四张表；火 1.5 / 冰 0.5 |
| `dummy_blue.json` | 蓝频道示例 | `channels:["blue"]`；火 0.5 / 冰 1.5 |
| `dummy_guard.json` | 防御/破防示例 | `guard` 配置 + `guard_bar` 100（25/s 回复、延迟 1.0s、破防硬直 1.2s、保护期 0.5s、破防回满）+ `combo_scaling` |
| `dummy_phase.json` | Boss 多阶段示例 | `phases:["p1","p2"]`；hurtbox `core_p1`/`core_p2`（优先级 3、倍率 1.5/2.0）+ 常驻 body；hitbox `swing_p1`（球）/`swing_p2`（胶囊）按阶段切换，未匹配体积在调试视图中标记 `active=false` |
| `element_matrix.json` | hit/hurt 元素组合特效测试样例 | `phases:["none","fire","water","lightning"]`；4 个 hitbox（`hit_none`/`hit_fire`/`hit_water`/`hit_lightning`）与 4 个按阶段隔离的 hurtbox（`hurt_none`/`hurt_fire`/`hurt_water`/`hurt_lightning`），无属性对无属性无特效、任一有属性按 `element_fx` 分侧出特效；`fx_reactions` 提供相克放大（水克火 `overcome` 1.5x + `reaction_steam`）、相生放大（雷遇水 `generate` 1.25x + `reaction_spark`）、抵消（火打水 `cancel`：无 reaction 档、hit/hurt 0.5x 保留基础特效）；各档用 `vfx.tint` 区分颜色：火 `[1.0,0.32,0.08,1.0]`、水 `[0.12,0.52,1.0,1.0]`、雷 `[0.98,0.84,0.16,1.0]`、steam `[0.72,0.90,1.0,1.0]`、spark `[0.78,0.45,1.0,1.0]` |

### 29.4 人眼验证场景（hitbox / hurtbox 高亮）

- 场景：`scenes/combat_verify.r3e.json`；脚本：`scenes/combat_verify.rhai`。
- 测试样例角色：场景通过 `assets` 段生成 AIR 资产小人 `WeaponMaster_GreatSword`；脚本顶部用 `import "greatsword_controller" as gsc;` 复用同目录 `scenes/greatsword_controller.rhai` 控制器（`ScriptHost::load_file` 为文件脚本启用同目录模块解析），先调 `gsc::on_start()` / `gsc::on_update(dt)` 驱动角色移动、动画、相机与输入，再把 AIR 视觉根名作为战斗 actor 绑定 `greatsword_hero`。控制器连招/旋风动作会直接命中模板里按动作时间窗绑定的 hitbox，无需手动调用 `combat_activate`。
- 启动（窗口人眼观察）：

```text
cargo run -p r3e-app -- scenes/combat_verify.r3e.json scenes/combat_verify.rhai
```

- 无窗口冒烟（只验证脚本/场景载入与固定帧运行无错误）：

```text
cargo run -p r3e-app -- scenes/combat_verify.r3e.json scenes/combat_verify.rhai --headless-frames 120
```

- **高亮口径（必须保留，便于人眼辨认）**：
  - hitbox 生效：亮橙红 `color(1.0,0.18,0.05)` + 自发光 `(1.4,0.22,0.04)`；未生效/阶段不符/禁用：暗红 `(0.36,0.12,0.10)` + 弱发光；
  - hurtbox 生效：亮青绿 `color(0.05,1.0,0.85)` + 自发光 `(0.05,1.0,0.75)`；阶段不符/被破坏：暗青 `(0.12,0.28,0.30)` + 弱发光；
  - 每帧 `combat_debug_boxes()` → 复用预建的自发光 helper 节点：`sphere` 用 `sphere`、`box` 用 `cube`、`capsule` 用沿 `a→b` 对齐的 `cylinder`；`box`/`capsule` 均使用 DTO 返回的世界四元数 `rotation`（脚本内转欧拉 XYZ，含 ±90° 万向锁处理）设置朝向，因此附着在 `ik_hand_r` 上随挥砍旋转的刀刃盒与朝向飞行方向的剑气盒都显示真实世界姿态，不再是轴对齐近似；不依赖内置调试线框 pass。
- **初始站位与取景**：GreatSword 小人出生在 `(-1.5, 0, 0)`（控制器 `hero_data.origin` 与 AIR 资产 `position` 一致），`gsc::on_start()` 后脚本用 `motion_teleport` 把初始朝向设为指向目标木桩（约 `+X` 偏 `+Z` 81°；控制器默认 `facing=0` 朝 `+Z`，不修正会打偏），目标木桩在 `(0.1, 0, 0.25)`（与小人相距约 1.62m 且向右错开：既不重叠，又保证连招 `slash_1..3`、剑气 `qi_wave` 与 Boss `swing_p1`/`swing_p2`（尤其 `swing_p1` 球心在木桩 -X 方向 0.9m）都仍能命中小人，木桩模型 `target_body` 不会挡住小人）；相机采用 3/4 侧后方视角——场景 `camera` `position [-6.2,2.85,2.94] / target [-1.5,1.15,0]`（用于启动器内嵌静态预览），`combat_verify.rhai` 在 `gsc::on_start()` 后把控制器隐藏节点 `hero_cam` 覆盖为 `[-58, 17, 5.8]` 并同步 `camera()`（用于运行窗口与无头路径），两条路径的画面一致且小人与木桩左右错开。调试判定体积**默认隐藏**（`sys_view[0]=0`），按 `L` 随时显示/隐藏；角色侧为 hurtbox 胶囊 + `bone:ik_hand_r` 刀刃盒（`slash_1..13`）与旋风 root 空间 AOE 盒（`whirl_*`，在旋风动作窗口内显示）。
- **Hitbox 贴合与贴脸漏判修复（2026-12-29）**：
  - 武器贴合：AIR `WeaponMaster_GreatSword.air.bin` 中刀身网格 `GreatSword01_M` 在 `ik_hand_r` 局部空间的实际包围盒为 `X ∈ [-0.596, 2.052]`、`Y ∈ [-0.034, 0.034]`、`Z ∈ [-0.138, 0.138]` 米（X 为刀身轴）。`assets/combat/greatsword_hero.json` 的 `slash_1`/`slash_2`/`slash_3` 原为 `offset=[1.10,0,0]`、`half_extents=[0.95,0.045,0.145]`（只覆盖 X `[0.15, 2.05]`，漏掉刀柄与下段约 0.746m），现改为 `offset=[0.728,0,0]`、`half_extents=[1.324,0.034,0.138]`（覆盖 X `[-0.596, 2.052]`），回归测试 `r3e-combat/tests/core.rs::greatsword_hitboxes_cover_full_weapon_local_bounds` 锁定。
  - 贴脸漏判根因：`greatsword_hero` 连招 `drive` 带前冲位移，木桩/墙体作为物理障碍会置 `blocked=true`；运动模板默认 `default_rule.keep_action_progress_on_block=false`，撞到木桩当帧即取消运动动作并清空显式激活/hitbox 动作窗，角色越贴近木桩越早被打断（贴身时在窗口开启前就取消，只有约 1 帧窗口；远距离 2.5m 时前冲不撞木桩才完整命中）。修复：`assets/motion/greatsword_hero.json` 通过 `character_rules` 对全部攻击动作（`combo_01..13`、`whirl_*`、`focus_*`、`sp_*`、`exec_01..08`）设置 `keep_action_progress_on_block=true`，位移被物理裁剪但动作时间轴与 hitbox 窗口继续推进；闪避/滑铲仍保持原有撞墙打断语义。`r3e-script/tests/greatsword_controller_p3.rs` 已加断言。另注意运行期 `resolve_frame` 在意图动作切换（`action` 从 `None` 变为 `combo_01`）这一帧会重置该 actor 的显式激活与台账；脚本若在动作启动同帧显式 `combat_activate`，需延后一帧（见 `element_combo.rhai` 的 pending 激活处理）。
  - **前进+攻击动画慢放 / 命中脱节修复（2026-12-29）**：`MotionRuntime::finish_frame` 的 `anim_rate_hint` 原用被物理碰撞裁剪后的 `state.velocity_xz.length()`；贴木桩按住前进并左键时动作前冲速度被裁剪为 0，hint 掉到 0.02，控制器把挥砍动画放慢/冻结，而动作 elapsed 与 hitbox 窗口仍按真实时间推进，刀身与判定脱节导致无 hit FX。修复：动作态（`state.action.is_some()`）改用未裁剪的 `frame.desired_speed`（动作驱动目标速度）计算 `anim_rate_hint`，行走态仍用实际速度（贴墙行走停顿语义不变）。回归测试 `r3e-action-motion/tests/physics_channels_overlap.rs::blocked_action_keeps_animation_rate_hint_from_desired_speed`。
  - **连招后续段 / 旋风无命中特效修复（2026-12-29）**：控制器连招实际有 13 段（`combo_01..13`）且旋风有 `whirl_start/loop/end/p1/p2`，原模板仅 `combo_01..03` 三个 hitbox，故第 4 段起及旋风无判定、无 combat 击中特效。现补齐全 13 段刀刃盒与 5 个旋风 root AOE 盒；`whirl_loop` 为持续窗 + `max_hits_per_target=0` + `rehit_interval=0.34` 周期命中并引用 `ring_hit`。回归：`r3e-combat/tests/core.rs` 配置断言 + `r3e-runtime/tests/combat_actions.rs`（`combo_04..13` 逐段命中并产出表现描述符、`whirl_loop` 周期多段命中与 cue 数一致）。
  - **取消开场自动动作**：`scenes/combat_verify.rhai` 删除开场第 1 帧自动手动特效演示与第 24 帧自动 `hero_skill` 剑气请求；连招/旋风/剑气/手动演示全部手动按键触发。
- 控制器键位（`greatsword_controller.rhai`）：`WASD` 移动、`Shift` 跑、`U`/鼠标左键 连招（完整 13 段 `combo_01..13` 驱动 `slash_1..13`，每段命中都有 combat 击中特效）、**`Z` 远程剑气斩（状态 53 `SwordQi`：`keymap.sword_qi`）**、`1` 旋风（`whirl_start`/`whirl_loop`/`whirl_end`/`whirl_p1`/`whirl_p2` 动作，均有 root AOE hitbox；`whirl_loop` 周期多段命中并出 `ring_hit` 特效）、`J` 跳、`K` 闪、`C` 滑铲、`V` 冲刺、`I`/鼠标右键 防御、`F` 锁定、`0` 复位、`9` 开关 IK。控制器新增正式 SwordQi 状态：`loco_sword_qi` 进状态 53 播放非循环 `Whirlwind_Start`（不请求运动动作，位置保持），`apply_sword_qi` 在 AIR notify `sword_qi_end`（帧 12 / 0.40s）收招回 Idle；`collect_input` 额外读取隐藏节点 `hero_skill.x > 0.5` 作为外部 `sword_qi` 按下请求、`hero_attack.x > 0.5` 作为外部 `attack` 按下请求，均在消费后清零（节点不存在时 `get_pos` 返回零，不影响独立控制器场景/夹具），供外部脚本/测试走同一状态机。
- 战斗验证键位：`B` 循环切目标模板（default / red 盾 / blue / guard / phase Boss），`Q` 循环 hero 战斗频道覆盖（default→red→blue，同时同步剑气 actor 频道；场景频道注册表只由场景节点 `channels` 汇总，故 `combat_verify.r3e.json` 有两个隐藏声明节点 `sys_ch_red` / `sys_ch_blue` 分别携带 `channels:["red"]` / `["blue"]`。缺声明时 `mask_for_names` 把未知频道编成 0 位掩码，即使 hero 与木桩都写 `red` 也是 `0 & 0 = 0`，永远不命中），`E` 重置当前目标与英雄计数/武器耐久，`G` 开关目标防御，`P` 切换 p1/p2 阶段，`T` 开关目标无敌，`M` 目标为 phase Boss 时发动当前阶段 Boss hitbox（p1 球 / p2 胶囊）打 hero；**`Z` GreatSword 远程剑气斩（控制器驱动）**——由控制器状态 53 播放 `Whirlwind_Start` 起手并由 AIR notify `sword_qi_end` 管理收招，本脚本监听 `hero_state`（`[state_id, state_time, aux]`）与 `anim_events()`，收到 AIR notify `qi_release`（`Whirlwind_Start` 帧 5 / 0.1667s）时从身前释放紫白自发光椭圆剑气波 `qi_root`+`qi_halo`+`qi_core`，沿指向目标的方向以 2.8m/s 飞行 1.15s；飞行 0.14s 后开启 `sword_qi/qi_wave` 判定，命中/格挡/克制/破防即爆裂并转入 0.42s「命中爆裂」态，自动触发 `sword_qi` 模板 `qi_hit`/`qi_crit`/`qi_block`/`qi_guard_break` 的紫白爆裂粒子 + 音效 + 强震屏 + 手柄震动；对蓝木桩为冰属性克制走 `qi_crit`，对开防御木桩可验证 `qi_block`/`qi_guard_break`；**`X` 手动命中表现演示**（在目标胸口同时触发火花粒子 + 音效 + 镜头震动 + 手柄震动，无需命中事件），**`Y` 开关全部命中特效**（`fx_set_enabled`），**`L` 显示/隐藏 hitbox/hurtbox 判定体积**（启动默认隐藏）；**`8` 武器刀光剑影总开关**（默认开），**`-` 能量环绕开关**（默认开）。
- 刀光剑影与能量环绕（实时跟随刀刃 + 开关双通道）：脚本运行时创建 48 个自发光刀光球 `trail_0..47`（24 组刀尖/刀身中段采样）、8 个环绕光球 `aura_0..7` 与隐藏状态节点（`sys_trail`/`sys_blade`/`sys_aura`/`hero_skill`）。刀光**不再依赖 notify 固定帧**：每帧从 `combat_debug_boxes(hero)` 读取 `attach:"bone:ik_hand_r"` 刀刃盒的世界中心与四元数，沿盒体局部 +X 轴取刀尖（`center + axis * half_x`）与刀身中段（`center + axis * half_x * 0.25`），用 `sys_blade` 存上一帧刀尖位置计算实际位移速度；速度超过阈值（0.06 m/帧）即起手并压入一帧历史采样（上限 24 组，整体后移），低于阈值 0.16s 后渐隐收尾；仅当控制器状态为连招/旋风/剑气（15/16/17/45/46/47/53）时允许起手，避免 Idle 首帧骨骼收敛误触发。渲染时球体按采样序号由头到尾变暗变小（`k=1-i/h`，`f=k*k*fade`），刀光严格贴合真实挥砍轨迹而不提前于武器。能量环绕为 8 颗紫/青交替自发光球沿椭圆双轨（rx 0.95 / rz 0.62）绕人旋转、上下起伏 + 呼吸缩放，脉冲由 AIR notify `aura_pulse`（`Combo_Attack03` 帧 38、`Whirlwind_Start` 帧 6）触发 0.45s 增强；脚本同时识别 `aura_on`/`aura_off`/`aura_toggle`。`8`/`-` 可随时开/关；关闭刀光后历史采样立即收起（停在 `-50m`），关闭环绕后隐藏光球。
- 无开场自动动作：脚本不再自动演示手动命中表现、也不自动请求剑气斩；连招（`U`/左键）、旋风（`1`）、剑气（`Z`）与手动表现演示（`X`）全部手动按键触发。调试判定体积启动默认隐藏（干净展示小人与木桩），按 `L` 才显示；显示状态下剑气飞行/命中爆裂期间依然照常显示（`draw_volumes` 只受 `L` 总开关控制，不再按 `qs` 剑气阶段自动隐藏）。HUD 显示：上半区为控制器状态/片段/位置/操作；下半区为 hero 根名/控制器片段/战斗频道/显式激活/武器耐久，目标防御状态/阶段/无敌/护盾与防御条/硬直·格挡硬直·顿帧·破防剩余，当帧事件与最近事件摘要、`combat_stats()` 与 `combat_counters()` 累计值，底部 `FX` 行显示 `fx_stats()`（开关状态、cues、vfx/sfx 执行与抑制、shake/rumble 触发次数、震屏 active、粒子存活与音频槽、最近触发），`cv_qi` 行显示剑气状态（待机/控制器蓄力(SwordQi)/飞行 t 位置方向/命中爆裂），新增 `cv_skill` 行显示刀光剑影/能量环绕开关、刀光状态（待机/跟随刀刃/渐隐，含 `采样=count [blade:ik_hand_r 实时跟随]` 标记）与环绕脉冲值。
- 远程剑气检验成果（H4 远程样例）：手动按 `Z` 触发的控制器 SwordQi 通过场景节点 `qi_root` 移动 + `combat_activate("qi_root","qi_wave",...)` 走真实命中判定，命中时事件行出现 `hit qi_root->target [qi_wave->body] dmg=32`，下一帧 `FX` 行 `cues=1`、`最近=hit qi_root->target`、`vfx/sfx/shake/rumble` 计数增加且 `shake active=true`，目标行进入 hitstun，`cv_qi` 显示「命中爆裂」，`cv_skill` 显示刀光「跟随刀刃/渐隐」。控制器测试 `crates/r3e-script/tests/greatsword_controller_p3.rs::sword_qi_state_plays_whirlwind_start_then_returns_to_idle` 覆盖按键 `Z` 与 `hero_skill.x` 外部请求两条入口。
- 命中表现自动触发（H4）：控制器连招、远程剑气（`sword_qi`）或 `M` 键命中/格挡/克制/破防时，`CombatHost` 在结算同帧把原生命中/格挡事件按模板 `fx_profiles` 编译为 `FxCueDto` 入队（不经脚本 Map），`EngineApp` 在同帧 `particles.update` 之前消费：世界坐标直生粒子（资产 `Arc` 缓存 + 同档上限 + TTL）、音频 key 池 3D 播放、确定性伪噪声震屏（渲染前叠加到 `scene.camera`、渲染后立刻恢复，不污染脚本/音频/拾取）、手柄 `gilrs::ff` 震动（无 FF 手柄/无设备静默跳过）；全部受 `fx_enabled` 与分通道开关控制。
- **事件驱动与 AIR notify 契约（2026-12-28）**：控制器脚本 `scenes/greatsword_controller.rhai` 不再维护动画时长/事件窗口表（已删除 `combo_durs` / `strafe_*_dur` / `whirl_dur` / `sp_dur` / `exec_durs` / `window` 等手写时长），状态转换只消费 AIR notify（脚本每帧读 `anim_events()`，用隐藏节点 `hero_evt` / `hero_evt2` 做本帧锁存与粘滞锁存）。全部 192 个动画（含 ` (2)` 变体）都带 `end` notify（位于片段最后一帧：`frame = floor(duration*30 - 1e-4)`、`time = frame/30`，`fps=30`）；其余事件帧号：
  - `cancel` / `hit`（连招/攻击片段）：`Combo_Attack01` 6/15、`Combo_Attack02` 6/15、`Combo_Attack03` 20/40、`Combo_Attack03_1` 21/45、`Combo_Attack03_2` 9/19、`Combo_Attack04` 7/15、`Combo_Attack05` 23/49、`Combo_Attack05_1` 12/27、`Combo_Attack06` 20/40、`Combo_Attack06_1` 8/18、`Combo_Attack07` 16/34、`Combo_Attack08` 16/36、`Combo_Attack12` 20/42；`SP_Combo_1` cancel 9、`SP_Combo_1_1` cancel 30。
  - `aura_pulse`：`Combo_Attack03` 38、`Whirlwind_Start` 6；`sword_qi_end`：`Whirlwind_Start` 12（0.40s）；`qi_release`：`Whirlwind_Start` 5（0.1667s，由 `combat_verify.rhai` 消费）；`whirl_tick`：`Whirlwind_Loop` 7（每轮触发，控制器计数 ≥5→强化 2、≥2→强化 1）。
  - `move_end`：`Dodge_F/B/L/R` 10、`Slide_F/B/L/R` 20；`slide_timeout`：`Slide_Loop` 12；`defense_resume`：`Defense_End` 7。
  - 事件按**片段动画时间**触发：动态速率状态（如 Run/Slide 的起步与循环）每帧由 `motion_step` 输出 `anim_rate_hint = speed / clip_base_speed × attributes_eff.anim_rate_scale` 并 `set_anim_speed`，所以事件到达的墙钟时间比标称片段时长更晚（测试用 `tick_until_state` 等待状态转换）。
  - **动画事件编辑流程**：用 `E:\anim-editor` 打开 `E:\re\assets\anim\GreatSword\WeaponMaster_GreatSword.air.bin`（仓库副本在 `E:\anim-editor\assets\anim\GreatSword\WeaponMaster_GreatSword.air.bin`），选中动画在 Notify 轨道可视化查看/增删/拖动事件，编辑 `time` / `end_time` / `name` / `category` / `payload` / `once_per_loop`，导出 `.air.bin` 后覆盖放回 `E:\re\assets\anim\GreatSword\WeaponMaster_GreatSword.air.bin`；引擎读取嵌套 `animations[].notifies[]`（见 §28.1.9）。`scenes/combat_verify.r3e.json` 已移除手写 `anim.events`，场景隐藏节点新增 `hero_evt` / `hero_evt2` 供控制器锁存事件。
  - **动画速率接入属性模型（力量 / 质量指数，2026-12-28）**：属性模型拆成两个独立开关：`AttributeModel.enabled` 控制运动模板系数（起步/击退/跳跃/发力等），`AttributeModel.anim_rate_enabled`（默认 false）只控制动画速率；未启用的一方系数恒 1.0，`attribute_scale: Ignore` / `ignore_attributes` 同时关闭双方。`AttributeModel` 新增 `anim_rate_from_strength`（默认 0.0）与 `anim_rate_from_mass`（默认 0.0），开启 `anim_rate_enabled` 后 `anim_rate_scale = clamp(strength^k_str × mass^-k_mass, min_scale, max_scale)`；结果经 `AttributesEff.anim_rate_scale`（脚本 `motion_step` 输出的 `attributes_eff.anim_rate_scale`）暴露。`anim_rate_hint = speed / clip_base_speed × anim_rate_scale`；控制器对动态速率状态使用该 hint，对其余状态每帧按 `out.nrate × anim_rate_scale` 调 `set_anim_speed`（切片段时 `play` 速率同样乘该系数），因此 `motion_set_attributes` 的 buff/debuff 当帧改变所有片段播放速率。`assets/motion/greatsword_hero.json` 已同时开启 `enabled` 与 `anim_rate_enabled` 并配置 `0.5 / 0.5`（属性 1/1 时系数恒 1.0、行为不变；力量 4 → 动画速率 ×2、质量 4 → ×0.5）；`clip_speed` 仍是每片段标定基准速度（m/s，用于不滑步，不是属性系数）。另外 `combat_verify.r3e.json` 的 `target_body` 已绑定静态 `box` `solid` 物理碰撞体：角色运动胶囊会被木桩物理阻挡且不产生 combat 事件；hitbox/hurtbox 只做战斗判定与调试显示，不进入物理世界、可相互穿过。
  - **Notify payload 规范与分发现状**：编辑器把 `payload` 当自由 JSON（不强校验字段，推荐对象且 ≤16 KiB，示例见 `E:\anim-editor\docs\13-user-guide.md` §6.2），`category` 仅做过滤/路由提示。引擎侧 `absorb_animation_notifies` 将其归一成字符串（`null`→空、字符串原样、其它 JSON 序列化），随 `anim_events()` 的事件 Map 字段 `payload` 交给脚本（缺失为空串）；**没有内置的「payload → 函数/资源」自动调用**，脚本必须按 `name` 分支后自行调用引擎 API（目前 `GreatSword` 事件的 payload 均为空）。唯一有字段白名单的消费端是运动模板 `notify_cues`（键 `"<clip>|<name>"`，由 `apply_air_notifies` 从 AIR 映射或手写模板）：`scale ∈ [0,16]`、`duration ∈ [0,60]`（0=瞬发）、`vector`/`angular` 为 `[x,y,z]` 且模长 `≤ 1000`，按载荷自动选 `AddRotation`（angular 非零）/`AddDisplacement`（vector 非零）/`Accel`（否则纯标记），未知键忽略，类型/范围非法整批拒绝；该路径驱动运动状态而非外部资源。`category / end_time / once_per_loop` 目前只有编辑器播放/展示语义，引擎运行时未消费（`AnimNotifyClip` 仅保留 `clip/time/name/payload`）。

### 29.5 命中表现架构与脚本入口（H4）

- 能力面：`r3e-core::host::combat_fx`（`CombatFxReq`/`CombatFxRsp`/`CombatFxStatsDto`/`FxCueDto`/`FxProfileDto`/`NullCombatFxHost`/闭包适配）；`r3e-script` 只依赖 `r3e-core`，不依赖 `r3e-combat`/渲染/音频后端。
- 运行时执行器：`r3e-runtime::combat_fx::CombatFxRuntime`（队列消费、冷却/槽位轮转、开关抑制、确定性震屏采样、统计；纯逻辑可单测）+ `r3e-runtime::combat_fx_pool::FxParticlePool`（资产 `Arc` 缓存、同 key `max_active` 淘汰最旧、全局存活上限 24、TTL 销毁、场景重建清空）+ `app/combat_fx_drive.rs`（粒子/音频/`gilrs::ff`/相机震屏四个后端的落地与恢复）。
- 帧内顺序：`scripts.tick` → `combat.frame_end`（同帧显式 `combat_resolve` 时宿主跳过） → `drive_combat_fx`（消费描述符、生成/回收粒子、播 3D 音效、触发手柄震动）→ 动画/物理/世界矩阵 → `particles.update`（新粒子同帧推进）→ 音频空间化 → 渲染前叠加震屏 → 渲染后恢复相机。
- 脚本命令（11 唯一名 / 13 次注册，全归 `Domain::Physics`、无 RPC；`fx_shake` 与 `fx_particle_ex` 各一处重载）：
  - `fx_shake(trauma)` / `fx_shake(trauma, duration)`、`fx_rumble(low, high, duration_ms)`；
  - `fx_particle(effect, x, y, z)` / `fx_particle_ex(effect, x, y, z, backend, scale)` / `fx_particle_ex(effect, x, y, z, backend, scale, r, g, b, a)`（末 4 参为 RGBA 颜色参数入口，覆盖粒子初始色）；
  - `fx_sound(path, x, y, z)` / `fx_sound_ex(path, x, y, z, volume, min_dist, max_dist)`；
  - `fx_enabled()` / `fx_set_enabled(on)` / `fx_set_channel(channel, on)`（`vfx`/`sfx`/`shake`/`rumble`）；
  - `fx_stats()`（固定键：开关 5 项、`cues`/`vfx_spawned`/`vfx_suppressed`/`sfx_played`/`sfx_suppressed`/`shake_triggered`/`rumble_triggered`/`manual_requests`/`rejected`/`active_particles`/`audio_keys`/`shake_active`/`shake_trauma`/`shake_offset`/`last_trigger`/`last_attacker`/`last_target`/`last_point`）；
  - `fx_clear()`（清运行态与未消费描述符，保留开关；场景重载 `run_rebuild_hook` 自动调用）。
- 资源与性能口径：命中表现描述符只在命中/格挡事件产生（每帧零分配常态）；粒子资产生成命中只解析一次并共享 `Arc`，`spawn_cached_effect` 不再读盘；配置了 `vfx.tint` 时仅在实例副本上覆盖 emitter `initial_color`，不重复解析资产；粒子世界坐标直生（`node=None`）不建场景节点、不触发场景重建；音效 key 池大小 = `max_concurrent`，同 key 重播截断旧实例，冷却期内直接抑制；震屏与手柄震动为纯数值叠加，头显/无手柄/无音频设备环境静默降级但统计照常累计（供 headless 断言）。

### 29.6 脚本消费与自动化测试落点

- 脚本命令表（21 条，见契约 §7.2 / `cmd_spec`）：`combat_create`、`combat_channel`、`combat_hurtbox_channel`、`combat_hurtbox`、`combat_phase`、`combat_guard`、`combat_invulnerable`、`combat_activate`、`combat_deactivate`、`combat_reset_hits`、`combat_reset_counters`、`combat_resource`、`combat_set_resource`、`combat_add_resource`、`combat_reset_resource`、`combat_counters`、`combat_resolve`、`combat_events`、`combat_state`、`combat_stats`、`combat_debug_boxes`（五处重载：`combat_channel` / `combat_hurtbox_channel` / `combat_phase` / `combat_activate` / `combat_debug_boxes`）。
- 事件 Map（`combat_resolve` / `combat_events` 元素）键集合固定齐全，按 `kind` 取 `hit` / `block` / `resource` / `notice` 字段；`combat_state` / `combat_counters` / `combat_stats` / `combat_debug_boxes` 同样固定键。
- 自动化断言：
  - `crates/r3e-runtime/tests/combat_host.rs`：模板扫描/校验、显式与动作窗命中、频道继承/同帧切换/覆盖、肉质/克制/耐久吸收与破盾、防御/格挡/防御条/破防/硬直/顿帧/连段修正、无敌抑制、Boss 阶段切换、重载清理与显式同帧去重；
  - `crates/r3e-script/tests/combat_commands.rs`：命令参数搬运、输出 Map 固定键与重载、`NullCombatHost` 安全降级；
  - `crates/r3e-core/src/host/combat_null.rs`：DTO/Null/闭包适配单测；
  - `crates/r3e-combat/tests/fx_profiles.rs`：`fx_profiles` / `hitbox.fx` 缺省、非法触发类型/引用/范围/空档反例；
  - `crates/r3e-core/src/host/combat_fx.rs`：`NullCombatFxHost` 安全降级与闭包适配单测；
  - `crates/r3e-runtime/src/combat_fx_tests.rs`（`combat_fx.rs` 的测试模块）：自动描述符四通道派发与统计、tint 透传、音效冷却/槽位轮转/通道开关、手动请求（含 tint 校验）与清态、震屏衰减与不重启更强/更弱规则；
  - `crates/r3e-runtime/src/combat_fx_pool.rs`：真实 `hit_spark.ron` 缓存、同 key LRU 淘汰、TTL 回收、缺失资产报错不 panic、tint 覆盖不破坏资产缓存；
  - `crates/r3e-runtime/src/app/combat_fx_drive.rs`：相机本地/方向震屏位移与滚转、FOV 冲击单测；
  - `crates/r3e-runtime/src/app/combat_fx_e2e_tests.rs`：无头端到端（脚本激活 hitbox → `CombatHost` → 表现描述符 → 粒子池真路生成 → 统计/震屏 → TTL 回收）；
  - `crates/r3e-runtime/tests/combat_host.rs`：新增命中/克制/格挡/破防四类表现描述符断言；
  - `crates/r3e-runtime/tests/combat_actions.rs`：连招 `combo_04..13` 全段命中并产出含粒子表现档的 cue、`whirl_loop` 周期多段命中与 cue 数一致；
  - `crates/r3e-script/tests/combat_fx_commands.rs`：11 条 `fx_*`（含 `fx_particle_ex` 颜色重载）参数搬运、`fx_stats()` 固定键、空宿主降级。
- 场景重载 / 热重载：`ScriptHost::run_rebuild_hook` 自动调用 `combat.clear()`；模板来自扫描结果，不随运行态清空。
- 场景脚本模块复用：`ScriptHost::load_file` 为文件脚本设置了以脚本所在目录为基准的 Rhai `FileModuleResolver`，因此 `scenes/*.rhai` 可用 `import "模块名" as alias;` 复用同目录脚本函数（`combat_verify.rhai` → `greatsword_controller.rhai`）；`load_str` 不设置解析器，既有内联脚本不受影响。

### 29.7 元素属性组合特效（hit/hurt 双方各自出特效）

- **元素词表约定**：`option` 省略 / `null` / `"none"`（忽略大小写）= 无属性；`"*"` 仅用于 `fx_reactions` 的 `hit_element`/`hurt_element` 通配（含无属性）；其余为普通 token（≤32 字符、不能含空白/控制字符）。
- **`element_fx`**：`element → { hit_profile?, hurt_profile? }`。`hit_profile` 是攻击方侧默认表现档，`hurt_profile` 是受击方侧默认表现档；至少声明其一，引用必须在 `fx_profiles` 中存在。无属性（none）不配置条目即无基础特效。
- **`fx_reactions`**：元素组合规则数组，每条字段：
  - `id`（必填、唯一 token）、`hit_element`、`hurt_element`（各自支持省略/`none`/`*`）；
  - `trigger`：`hit`（默认，匹配命中与暴击）/ `crit`（仅暴击）；格挡/破防不走组合管线（仍走 `hitbox.fx`）故不接受；
  - `relation`（可选标签，原样透传到该规则产出的全部 cue，如 `overcome`/`generate`/`cancel`）；
  - `hit_profile` / `hurt_profile`（可选覆盖 `element_fx` 默认侧档，必须引用存在）；
  - `hit_scale` / `hurt_scale`（可选，`[0, 8]`，乘算该侧表现档；`<= 0` 表示该侧不产出 cue，缺省 1.0）；
  - `reaction_profile`（可选，追加第三侧反应档，引用存在）与 `reaction_scale`（`[0, 8]`，缺省 1.0；`0` 或未配置 `reaction_profile` 时不产出反应 cue）；
  - `priority`（`[-1000, 1000]`，缺省 0）：高者优先；同 priority 时精确 `trigger="crit"` 优先于 `"hit"`，再按声明顺序先者优先；
  - 每条规则必须至少声明一个有效效果字段（`hit_scale`/`hurt_scale`/`hit_profile`/`hurt_profile`/`reaction_profile`）。
- **解析口径**：命中时先取最佳匹配规则（没有规则命中时按两侧 `element_fx` 默认档、倍率 1.0）；hit 侧有效档 = 规则 `hit_profile` 或 `element_fx[hit_element].hit_profile`，有效倍率 = 规则 `hit_scale` 或 1.0，倍率 `> 0` 且档存在才产出；hurt 侧同理（`hurt_element` 取目标命中 hurtbox 的 `element`）；reaction 侧仅在规则配置 `reaction_profile` 且 `reaction_scale > 0` 时产出。`none × none` 无基础档且无匹配反应规则，因此无任何 cue；任一方有属性（即使另一方为 `none`）至少产出有属性一侧的基础档。
- **倍率缩放（`scale_profile`）**：对表现档各通道按倍率缩放并夹紧——`vfx.scale × scale` clamp `[0.05, 20]`、`sfx.volume × scale` clamp `[0, 2]`、`camera_shake.trauma × scale` clamp `[0, 1]`、`fov_punch × scale` clamp `[-20, 20]`、`rumble.low/high × scale` clamp `[0, 1]`；`FxCueDto.fx_scale` 记录本次倍率。
- **测试样例 `assets/combat/element_matrix.json`**：hitbox 4 种（无/火/水/雷）× hurtbox 4 种（按 phases `none`/`fire`/`water`/`lightning` 隔离，运行时用 `set_phase` 切换）。基础档：`hit_fire`/`hit_water`/`hit_lightning` 与 `hurt_fire`/`hurt_water`/`hurt_lightning` 各为 1.0x，并通过 `vfx.tint` 按元素着色（火橙红 / 水蓝 / 雷金黄，反应档 steam 青白 / spark 紫白）。反应规则：
  - `water_over_fire`：hit=water、hurt=fire、`relation="overcome"`、hit/hurt/reaction 三侧 1.5x、追加 `reaction_steam`（1.5x）——相克放大样例；
  - `lightning_on_water`：hit=lightning、hurt=water、`relation="generate"`、三侧 1.25x、追加 `reaction_spark`（1.25x）——相生放大样例；
  - `fire_vs_water_cancel`：hit=fire、hurt=water、`relation="cancel"`、`hit_scale=0.5`、`hurt_scale=0.5`、`reaction_profile=null`、`reaction_scale=0.0`——抵消样例：不产出 reaction cue，仅保留两侧 0.5x 基础特效（满足有属性必有特效）。
- **兼容与测试**：未声明 `element_fx`/`fx_reactions` 的旧模板命中仍走原单条 `hitbox.fx`；默认 combat 模板扫描数量为 8（新增 `element_matrix`）。单测：`crates/r3e-combat/tests/element_combo_fx.rs` 5 条（4×4 矩阵、分侧基础档、相克/相生放大、抵消与校验反例）；`crates/r3e-runtime/tests/combat_combo_fx.rs` 2 条（运行时多 cue/缩放/fields、旧模板单 cue 路径）。
- **展示场景（启动器可启动）**：`scenes/element_combo.r3e.json` + `scenes/element_combo.rhai`。启动器场景列表选择 `element_combo` 点启动即可（自动加载同目录伴生脚本），命令行：
  - 窗口：`cargo run -p r3e-app -- scenes/element_combo.r3e.json scenes/element_combo.rhai`
  - 无头冒烟：`cargo run -p r3e-app -- scenes/element_combo.r3e.json scenes/element_combo.rhai --headless-frames 900`
- **展示场景交互（全程手动，无自动行动）**：复用 `greatsword_controller.rhai` 驱动角色动作与相机；hero/target 均绑定 `element_matrix`，target 用 `combat_phase` 在 `none`/`fire`/`water`/`lightning` 间切 hurtbox，脚本在攻击动作进入时延后一帧显式激活当前选择的 `hit_none`/`hit_fire`/`hit_water`/`hit_lightning`。`Q` 切 hit 元素、`E` 切 hurt 元素、`U`/鼠标左键攻击、`L` 开关调试球；已删除角色/木桩装饰圆球（原 `target_core`）与自动循环演示（原 `T`/`sys_auto`），调试 hitbox/hurtbox 球默认隐藏（`sys_view[0]=0`）仅 `L` 临时显示，木桩本体按 hurt 元素着色。属性特效通过粒子颜色区分（火橙红 / 水蓝 / 雷金黄 / steam 青白 / spark 紫白）。**FX 系统参数入口**：模板侧 `fx_profiles.<id>.vfx` 的 `effect/backend/ttl_sec/max_active/scale/tint` 为数据参数入口；场景脚本侧 `G` 总开关（`fx_set_enabled`）、`B/N/M/R` 分别开关 `vfx/sfx/shake/rumble` 通道（`fx_set_channel`）、`P` 清空运行态（`fx_clear`）、`H` 用当前元素颜色手动触发一次参数化粒子（`fx_particle_ex` 10 参 RGBA 重载），HUD `ec_param` 行实时显示开关/手动请求/拒绝统计。HUD 显示当前组合、hit/hurt/reaction 三侧明细，并用 `fx_stats().cues` 累计与攻击前基线差值显示「本击 cues 增量」验证无×无为 0、基础双侧为 2、反应放大为 3、抵消为 2。

### 29.8 装配编辑器（已取消 GUI，仅保留数据层）

启动器内的 **装配编辑器 GUI 已取消**：启动器恢复单工作区（不再有「启动器 | 装配编辑器」切换、`--editor` 启动参数及 `ui_editor.rs` / `ui_editor/*` / `ui_workspace.rs`）。场景/模板/控制器仍按手写 JSON + Rhai 流水线维护。

- 保留的数据层：`crates/r3e-launcher/src/editor/`（`scene.rs` / `combat.rs` / `controller.rs` / `json_util.rs`，不依赖 egui，纯逻辑 16 条单测）与 `src/task_status.rs`；`editor::mod` 中的跨模块动作枚举随 GUI 一并移除。
- 不开窗口的数据层验收：`cargo run -p r3e-launcher -- --editor-smoke`（加载 `combat_verify` 场景 / 伴生脚本 / 控制器模块 + 战斗模板校验 + 控制器回写与源文本逐字一致性 + 特效资产扫描）。

## 30. 静态解读工具：r3e-read / r3e-read-gui

独立、只读、离线的「场景 JSON + 配套 Rhai」阅读解析器，按引擎启动口径输入，不执行脚本、不建渲染/物理、不写任何文件。方案与边界见 `docs/已完成/脚本阅读解析器设计方案.md`。

- **命令行**：`cargo run -p r3e-reader --bin r3e-read -- [场景.json] [脚本.rhai] [--root DIR] [--json] [--scene-only] [--script-only] [--no-refs] [--strict]`。不传参回落 `assets/scene.json` + `scripts/main.rhai`；只给场景时按启动器伴生规则找同目录 `<stem>.rhai`；`--json` 输出固定 schema `r3e-reader/1`（键按字典序稳定、同输入逐字节一致）。退出码 0 成功 / 1 有 error（`--strict` 时 warn 也算）/ 2 用法错误。
- **AIR 文件阅读解析（2026-12-28）**：`r3e-read <模型.air.bin|模型.air.json>`（或 `--air FILE`；GUI 新增 AIR 输入框/选择按钮/拖入）独立解读 AIR：AIRB v1 解析 20 字节头（magic/version/meta_len/blob_len）+ JSON 元数据 + 实际 blob 长度校验，AIR JSON 直接解析；输出格式/版本/生成器/来源/单位/blob、节点/网格（AIRB span 取顶点与三角数）/材质/贴图/蒙皮/动画（时长、tracks、逐条 notify 时间/名称/category/payload/end_time/once_per_loop）/位移曲线、notify 汇总与事件名，以及诊断（`air.truncated` / `air.version` / `air.format` / `air.meta_json` / `air.blob_mismatch` / `air.notify.out_of_range` / `air.notify.empty_name` / `air.issue` 等）；文本报告新增 `== AIR 解读 ==`，JSON 新增顶层 `air` 字段与 `inputs.air`。只给 AIR 时进入独立模式，不回落默认场景/脚本；场景引用 AIR 时仍自动汇总 notify（见 §28.1.9）。
- **场景配置一览（自动摘要）**：文本报告在「启动输入」后紧跟 `== 场景配置一览 ==`，JSON 新增 `overview` 字段（`r3e-reader/1` 内追加，键仍按字典序稳定）。自动汇总：舞台（物件总数/可见/隐藏、频道声明、物理、相机 FOV）、资产（AIR/模型角色、视觉根前缀、初始片段、notify 数、IK 链数；AIR notify 取自 `.air.bin` 的 AIRB 头 JSON 或 `.air.json` 的 `animations[].notifies[]` / 顶层 `notifies[]`，不要求场景 JSON 重复声明 `anim.events`）、脚本（入口、函数数、模块、按域引擎调用统计、输入键、创建/引用节点数）、Rhai 模板绑定（`combat_create`/`motion_create` 的 actor→模板，运行期动态选择模板标 `<运行期动态选择>`）、模板实际角色与详情（战斗模板：hitbox 动作窗/伤害与 hurtbox/fx_profiles 摘要及角色判定分类；运动模板：动作数、velocity 驱动数、锁朝向数、速度档、角色胶囊、跳跃参数）、notify 事件对照与诊断计数。
- **桌面界面**：`cargo run -p r3e-reader-gui --bin r3e-read-gui -- [场景.json] [脚本.rhai] [--root DIR]`（eframe 0.38 独立窗口；支持路径输入、内置文件选择弹窗（默认定位 `<根>/scenes`）、拖入 `.json`/`.rhai`（Windows 显式开启 winit 拖放）、选新场景后脚本锁定为该场景同目录同名配套 `.rhai`（无配套则不加载脚本、不回落默认）、脚本「选择…」按钮只列出并允许该配套脚本、脚本输入框在选定场景期间只读、拖入其他 `.rhai` 被拒绝，清空场景字段后才恢复自由选择脚本；同时自动取消「仅脚本」、按选中文件向上探测项目根、仅场景/仅脚本/引用解析/严格选项、F5 解析；四个页签：报告（可过滤/复制）、诊断（按级别筛选，点击跳源码行）、源码（带行号与高亮）、JSON（复制）；底部状态栏显示通过/失败、诊断计数与耗时）；不修改启动器。
- **解析口径（不启用 rhai internals）**：场景解析/校验走 `r3e_doc`（`Document::from_json_str` + `set_base_dir` + `validate()`，Issue 以 `doc.` 前缀并入诊断）；Rhai 语法与函数签名走 `rhai` 公共 API（`Engine::compile` / `AST::iter_functions()`）；import/调用点/实参字面量由 `rhai_scan` 自研词法扫描器提取（跳过注释、嵌套块注释、字符串转义，支持尾随逗号与 `alias::fn` / `.method()` 区分，受限常量折叠 `let/const` 单赋值与纯字面量 `+`）。
- **引擎命令识别**：直接查 `r3e_core::cmd_spec::by_name`（排除 Meta 域），按域名/重载签名校验实参个数、记录 `cost`/`reversible`；Rhai 内建函数（`print`/`println`/数学/类型转换等）有独立白名单；其余归 `unknown` 报 `script.unknown_call`，实参个数不符报 `script.arity_mismatch`。
- **诊断码**：`input.io`、`input.scene_parse`、`input.script_compile`、`doc.*`、`module.missing` / `module.cycle`、`script.unknown_call`、`script.arity_mismatch`、`node.unknown`、`asset.missing`、`template.missing`、`perf.on_update_heavy`；notify 事件对照结果写入 `refs.events_matched` / `events_scene_only` 与 `script.events_mentioned`。
- **引用解析**：`combat_create` / `motion_create` 的字面量模板 → `assets/combat|motion/<名>.json` 存在性与 hitbox/hurtbox/fx_profiles 数量摘要；场景 `assets[].path` 与脚本 `assets/...` 字面量路径存在性；节点引用与场景 objects、资产 spawn 前缀、`create_node_json` 字面量/动态前缀（如 `trail_`）对照；`--no-refs` 关闭全部外部解析。
- **测试与基线**：`crates/r3e-reader` 23 条（含真实样例 `combat_verify` / `assets/scene.json`、场景配置一览与合成夹具），`crates/r3e-reader-gui` 6 条；`xtask/tests_baseline.json` 合计 4033；`xtask/dep_rules.json` 已登记两 crate（reader 仅依赖 core+doc，gui 仅依赖 reader 与 eframe 薄壳）。
