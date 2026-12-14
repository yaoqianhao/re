# B8 方案：`KHR_gaussian_splatting`（3D 高斯点云）

> 日期：2026-12-12（方案 / B8-a）/ 12-13（B8-b / B8-c）
> 状态：**B8-a / B8-b / B8-c 全部完成**（B8 收尾）；12-13 又补了 R1 基线恢复与零迁移的
> 全量实证（§13），此前「R1 对本批不可用」的说法已在 §1 / §2 / §5 精确化
> 上游规范：`KhronosGroup/glTF/extensions/2.0/Khronos/KHR_gaussian_splatting/README.md`
> 相关文档：`全套glTF渲染对齐路线图.md`（B8 行）、`docs/已完成/glTF接入能力清单_归档_20261214.md`

---

## 0. 为什么先写方案、不先写代码

B8 与 B0–B7 有一个根本区别：**前七批都是「同一套渲染范式里补能力」**，判据统一落在 R1
像素回归上；B8 是**换一套渲染范式**（点云 → 每点一个各向异性高斯椭球 → 屏幕空间椭圆
→ 深度排序 → 前向合成），而且：

1. **仓库里一个 splat 资产都没有**（153 个模型逐个 grep `gaussian` / `splat` 全为 0，
   `extensionsUsed` 也 0 命中）。R1 对**「splat 画对了没有」完全不可用** —— 样本里没有
   任何一张该被 splat 改变的图。（它对**「有没有碰坏老路径」**仍然可用，见 §13。这两件事
   在交付时被混成了一件事，收尾后分开处理了。）
2. 渲染是**顺序相关**的（前向 alpha 合成，back-to-front），这与现有所有 pass 的
   「顺序无关、可乱序绘制」的假设相反。管线结构、深度处理、目标格式都要重新论证。

所以这一批的验收必须换口径：**自建夹具 + 数值判据**（与 §A-4 那五个「样本外扩展」同一套
思路 —— 那里已经证明过「没有样本也能钉住」，靠的是夹具契约而不是像素）。

---

## 1. 规范原文要点（先钉死，别凭记忆写）

### 1.1 扩展对象（挂在 mesh primitive 上）

| 字段 | 类型 | 必需 | 默认 | 允许值 |
|---|---|---|---|---|
| `kernel` | string | 是 | 无 | 目前只有 `"ellipse"` |
| `colorSpace` | string | 是 | 无 | `"srgb_rec709_display"` / `"lin_rec709_display"` |
| `projection` | string | 否 | `"perspective"` | 目前只有 `"perspective"` |
| `sortingMethod` | string | 否 | `"cameraDistance"` | 目前只有 `"cameraDistance"` |

### 1.2 属性（注意命名空间前缀是 `KHR_gaussian_splatting:`）

| 语义 | 访问器 | 允许的分量类型 | 必需 |
|---|---|---|---|
| `POSITION` | VEC3 | 继承 glTF 基础规范 | 是 |
| `KHR_gaussian_splatting:ROTATION` | VEC4 | f32 / **snorm8** / **snorm16** | 是 |
| `KHR_gaussian_splatting:SCALE` | VEC3 | f32 / u8 / unorm8 / u16 / unorm16 | 是 |
| `KHR_gaussian_splatting:OPACITY` | SCALAR | f32 / unorm8 / unorm16 | 是 |
| `KHR_gaussian_splatting:SH_DEGREE_0_COEF_0` | VEC3 | f32 | 是 |
| `...SH_DEGREE_1_COEF_0..2` | VEC3 ×3 | f32 | 用 2/3 阶时必需 |
| `...SH_DEGREE_2_COEF_0..4` | VEC3 ×5 | f32 | 用 3 阶时必需 |
| `...SH_DEGREE_3_COEF_0..6` | VEC3 ×7 | f32 | 否 |

**阶数不可部分定义**（原文 "Spherical harmonic degrees MUST NOT be partially defined"）：
有 2 阶就必须有 1 阶，有 3 阶就必须有 1、2 阶。

### 1.3 渲染硬约定

- **primitive `mode` MUST 是 `POINTS`（0）**。
- splat 渲染时 **MUST 忽略** primitive 引用的 glTF 材质；不支持本扩展而退回点云时
  **才**用该材质。
- 核按 **3σ 截断**（Mahalanobis 距离 3）。
- 排序：按 splat 均值到**相机原点**的距离，**从后到前**（back-to-front）。
- 合成公式：`C = Σ_i c_i·α_i·Π_{j<i}(1 − α_j)`，负 `c_i` 钳到 0，最终 `C` 由实现做钳制/色调映射。
- 投影：`Σ' = J·W·Σ·Wᵀ·Jᵀ`（仿射雅可比近似），`Σ = M·C·Cᵀ·Mᵀ`。
- alpha 混合必须发生在**任何 gamma / 传递函数转换之前**；归一化缓冲要预乘 alpha、
  源混合因子设为 1。
- 非透视投影、负缩放/不可分解的节点矩阵：**渲染未定义**（可以拒绝）。
- `COLOR_0` 只是回退用的近似漫反射色：`0.282095·SH0 + 0.5` 再钳到 [0,1]，sRGB 空间还要先解码。

---

## 2. 样本现状与夹具策略

| 项 | 实测 |
|---|---|
| 仓库内 splat 资产 | **0**（153 模型全扫，`gaussian` / `splat` 0 命中） |
| 官方 Sample-Assets | 常见目录清单里也没有（`Scatter*` / `Splat` 只是名字像） |
| 可依赖的像素基线 | **对 splat 正确性：无**（样本里没有该被 splat 改变的图）；**对零迁移：有**，见 §13 |

**结论：必须自建夹具。** 五档，一次做完（**已拍板 2026-12-12**：`quantized` 与 `sh`
是两条独立风险 —— 前者考属性反量化口径，后者考方向性颜色 —— 晚做只是把发现问题的
时点推后，不省工作量）：

| 夹具 | 内容 | 钉住什么 |
|---|---|---|
| `splat_single.gltf` | 1 个各向同性 splat（scale 三轴相同），居中 | 投影中心位置、σ→像素半径映射、3σ 截断边界 |
| `splat_pair.gltf` | 2 个 splat，一近一远，屏幕上重叠 | **排序**（近的必须叠在上面）+ 前向合成公式 |
| `splat_aniso.gltf` | 1 个各向异性 splat（scale = [2,0.5,0.5]），绕 z 转 45° | 椭圆的**长短轴方向**（只对位置/尺寸的判据抓不到这个） |
| `splat_quantized.gltf` | 同 `splat_aniso`，但 ROTATION 用 snorm16、SCALE 用 unorm8、OPACITY 用 unorm8 | 反量化口径（漏了就会整体偏移或变形） |
| `splat_sh.gltf` | 1 个 splat，SH 到 2 阶，从两个相反视角看 | 高阶 SH 的方向性（1 阶就能看出「换方向变亮/变暗」） |

夹具用脚本生成（`scripts/gen_splat_fixtures.py`），不手工写二进制；
生成规则写进脚本注释，避免「夹具与实现一起错」。

---

## 3. 渲染方案

### 3.1 为什么不能直接复用 `PointList` 管线

现有 point 管线（阶段 C）是「点图元 + 单像素尺寸」，画出来是一个个 1 像素点。
splat 要的是**屏幕空间椭圆**（每个点覆盖几百像素），且**顺序相关**。两者只共享
「输入是点」这一点，其余全不同。所以走独立的 splat pass，`PointList` 管线原样保留给
`mode = 0` 的普通点云（那也是规范要求的回退形态）。

### 3.2 几何：实例化 quad + 片元高斯

```
每 splat 一个实例:
  顶点着色器:
    1. 取世界位置 p、四元数 q、缩放 s → Σ = R·diag(s²)·Rᵀ
    2. Σ' = J·W·Σ·Wᵀ·Jᵀ（W = 视图旋转，J = 透视雅可比）
    3. 取 Σ' 的 2×2 主子块求逆 → 屏幕空间二次型 A
    4. 两个特征值 → 主轴长度；quad 半边长 = 3 · sqrt(λmax)（3σ 截断）
    5. 输出 6 个顶点（两个三角形），附带 (中心屏幕坐标, A 的 3 个分量, 颜色, alpha)
  片元着色器:
    d = 屏幕偏移;  e = exp(-0.5 · dᵀ·A·d)          // 高斯权重
    if e < exp(-0.5·9) discard                      // 3σ 截断，省混合带宽
    color = c; alpha = opacity · e
    输出预乘 (c·alpha, alpha)
```

为什么选实例化 quad 而不是 compute：现有渲染层全是 render pipeline（`r3e-render` 没有
compute 基础设施），而 splat 的片元数远大于顶点数，实例化已经够；真到十万级再考虑
compute + tile。

### 3.3 排序

- **CPU 每帧排序**：按 `|p − camera_origin|` 降序（back-to-front），排序后写一份
  实例缓冲。`n` 在夹具上是 1~2，真实资产（若将来有）在万级 —— 每帧 O(n log n) 加一次
  上传，在万级仍是毫秒量级，先这样。
- **不做 radix sort**：规范只说「通常用 radix sort」，不是强制；等有真实资产量级再换。
- **超量级降级：分桶，不是「不排序」**（**已拍板 2026-12-12**）。超过阈值时不退回
  「不排序 + z 近似」——那等于把顺序相关性直接推翻，画面会出现整片错误遮挡，且看不出
  是故意的。改为**等距分桶**：按距离把 splat 分进固定桶数（如 1024），桶内保持原序、
  桶间从远到近依次绘制。这样仍然是 O(n)（计数 + 一遍重排），back-to-front 的**粗粒度
  顺序完全保留**，只损失同一桶内（距离相近）的部分顺序 —— 而距离相近的 splat 在屏幕上
  本来重叠面积就大、错序视觉损失最小。降级时打一条 warn 写明「已切分桶，桶内未排序」。
- 排序键用**相机原点**（规范原文 "length of the vector from the splat to the camera origin"），
  不是到像平面的距离 —— 这两者在透视下不等价，写错了远景顺序会错。

### 3.4 合成

- 目标：现有 **HDR 浮点目标**（`Rgba16Float`），混合在 gamma 前，符合规范。
- 混合态：`src_factor = One`、`dst_factor = OneMinusSrcAlpha`（预乘 alpha 的标准前向合成），
  `color_write` 全开、**深度测试关闭**（splat 之间靠排序，不靠 z）。
- 每帧清一次目标（不能与已有几何共用一个未清理的 pass）：splat 与三角形几何的**前后关系**
  本批不处理（见 §6 未做）。

### 3.5 颜色

- `SH_DEGREE_0_COEF_0` → 基色 `0.282095·coef0 + 0.5`，这是规范给 `COLOR_0` 回退算的式子，
  也是「只看 0 阶」时的正确取值。
- `colorSpace = "srgb_rec709_display"`：颜色值当显示域，混合后直接进色调映射；
  `lin_rec709_display`：当线性值，走与 PBR 相同的 HDR 路径。**两者不能混**，
  夹具里两种各出一张，判据要求「同一资产两种 colorSpace 出图不同」—— 如果相同，
  说明这个字段被忽略了。

---

## 4. 导入方案

### 4.1 为什么属性下标必须走原始 JSON

`gltf` crate 1.4 的 `Semantic` 枚举里没有 `KHR_gaussian_splatting:*` 这些语义。
实测（B8-a）三条结论：

1. `Semantic::checked("KHR_gaussian_splatting:ROTATION")` 落进 `Checked::Invalid`
   （它只认 `_` 前缀的 extras、`COLOR_n` / `TEXCOORD_n` / `JOINTS_n` / `WEIGHTS_n`）。
2. `Primitive::get(&Semantic::Positions)` 是**纯 BTreeMap 查表**、只按
   `Checked::Valid` 找，所以拿不到带前缀的属性，也**不会崩**（全仓没有
   `Primitive::attributes()` 调用点 —— 那个 `key.as_ref().unwrap()` 会在
   `Checked::Invalid` 上直接 panic，这条是**不能新增**的禁忌）。
3. 所以属性下标一律从 `gltf_ext_json` 那份 `Value` 里按字符串取
   （`meshes[m].primitives[p].attributes["KHR_gaussian_splatting:ROTATION"]`）。

**方案原文说「扩展对象也必须走原始 JSON」，实施时发现不必**：`gltf-json` 的
`extensions::mesh::Primitive` 有 `#[serde(flatten)] others: Map<String, Value>`，
未知扩展原样留在 `primitive.extensions().others["KHR_gaussian_splatting"]` 里，
就是一份 `serde_json::Value`。两者都行的场合选 JSON —— 因为属性下标本来就在那边，
一个入口比两个入口少一类「读到不同副本」的错。

**一个必须知道的副作用**：严格校验会因这些属性名报
`meshes[0].primitives[0].attributes["<invalid semantic name>"]: Invalid value`。
这不是数据坏了，是 crate 不认识这个名字，所以 `gltf_strict_repair` 的
recoverable 判据必须加一条 `strict_err.contains("invalid semantic name")`
（**收得很窄**：别的 `Invalid value` 照旧拒绝）。实测样本内 153 个模型
**0 个**带未知语义，所以这条放宽对现有资产零影响。

### 4.2 数据落点

**实施时改到 `AssetExtensions` 而不是 `AssetEntry`**：`AssetExtensions` 已经是
`#[derive(Default)]`，FBX / AIR / 程序化路径全是 `AssetExtensions::default()`
一行交白卷；挂在 `AssetEntry` 上则要改 6 个构造点。语义上也更对 —— 这就是一个扩展。

```rust
// asset_types.rs（不动 MeshAsset，避免污染三角形管线 → 零迁移）
pub enum SplatColorSpace { SrgbRec709Display, LinRec709Display }
pub const SPLAT_SH_TOTAL: usize = 16;

pub struct SplatCloud {
    pub name: String,
    pub node_path: String,
    pub count: usize,                 // 以下各表长度都等于它
    pub positions: Vec<[f32; 3]>,     // 世界坐标（bake_transform(world) + to_engine_axes）
    pub rotations: Vec<[f32; 4]>,     // world 旋转 ∘ 局部旋转，再过 Z 镜像
    pub scales: Vec<[f32; 3]>,        // 局部 scale × world 缩放绝对值
    pub opacities: Vec<f32>,          // 0..1
    pub sh: Vec<[[f32; 3]; 16]>,      // 每 splat 固定 16 槽（0→3 阶），未定义槽为 0
    pub sh_degree: u8,                // 0..3
    pub color_space: SplatColorSpace,
}
pub struct AssetExtensions { ..., pub splats: Vec<SplatCloud> }   // 默认空
```

**每个 splat primitive 一条记录，不与 `MeshAsset` 合并**：一个 mesh 里可能只有部分
primitive 带这个扩展，按 mesh 摊平会让索引错位。

`AssetExtensions` 加字段是纯增量：现有资产该字段恒为空，渲染侧不进入 splat 分支
→ 零迁移由构造保证。

### 4.2.1 为什么 `import_mesh` 一行都没改

`POSITION` 是**裸的标准语义**（不带前缀），所以 splat primitive 本来就会被
`decode_primitive` 读出位置、按 `mode = 0` 走 `PointList` 管线画成点云 ——
这正是规范要求的「不支持就用回退形态」。于是 B8-a 的可见交付**不需要写任何
渲染代码**，只需在 `import_gltf` 的节点循环之后补一遍扫描（`gltf_splat::collect`）。

### 4.3 校验清单（导入期就要拒绝，不要留到渲染）

| 拒绝项 | 理由 |
|---|---|
| `kernel != "ellipse"` | 只实现这一种；静默忽略等于画错 |
| `projection != "perspective"` | 规范写明非透视**渲染未定义** |
| `sortingMethod != "cameraDistance"` | 同上，唯一实现值 |
| SH 阶数部分定义（有 2 无 1 等） | 规范 MUST NOT |
| `mode != 0` | 规范 MUST |
| scale 有负值 | 规范 MUST NOT be negative |
| opacity 越界 | 规范 "Out-of-range values are invalid" |
| 旋转不是单位四元数（偏差 > 1e-3） | 规范说「无需重归一化」，但明显非单位说明数据坏了 |

---

## 5. 判据（这是本批的核心，替代 R1）

| 层 | 判据 | 判据为什么长这样 |
|---|---|---|
| 导入 | `gltf_splat_import.rs`：4 个夹具的 splat 数量 / 各属性长度一致 / 反量化后数值与脚本里的「期望值表」逐一相等（不是「近似」） | 反量化错一档就是整体变形，容差内比对看不出来 |
| 拒绝 | 7 条 MUST/违规各造一个最小 glTF，逐个断言返回 `Err` 且**错误信息点明违规字段** | 「静默忽略」比「报错」难查得多（B6/B7 都吃过这个亏） |
| 投影几何 | 单 splat 夹具：断言椭圆在屏幕上的**包围盒中心**误差 ≤ 1 像素、**长短轴比值**与 `sqrt(λmax/λmin)` 一致（±5%）、3σ 之外像素与背景**逐字节相同** | 位置/尺寸/截断三件事，任何一个错都出不了正确包围盒 |
| 各向异性 | `splat_aniso`：把椭圆主轴方向与「缩放轴经旋转后的投影方向」比，夹角 ≤ 3° | 各向同性 + 旋转会掩盖「旋转没生效」 |
| 排序 | `splat_pair`：重叠区像素颜色等于**后向手算**的前向合成值（±2 LSB）；把两个 splat 位置对调后颜色**必须改变** | 只用「画出来了」判不出来顺序；对调后颜色的变化是最便宜的顺序判据 |
| 合成 | `splat_pair` 的 alpha 权重和与 `1 − Π(1−α)`（±1%） | 前向合成的归一化性质，与具体实现无关 |
| 颜色空间 | `splat_single` 两种 `colorSpace` 各一张，要求**出图不同**且各自与「按该空间解释的期望值」一致 | 字段被忽略时两张图会完全一样 |
| SH 方向性 | `splat_sh`（2 阶）从 +Z 与 −Z 两个相机看，要求颜色**不同**且亮度差方向与 1 阶系数符号一致 | 高阶 SH 完全没实现时两个视角会一样 |
| 零迁移 | 全量 `cargo test --workspace` + R1 全量（期望：**与 B7 结束时逐字相同**，一个新记录都不该有） | `AssetEntry` 加了字段、渲染加了分支，这是唯一能证明「没碰老路径」的判据 |

> 强调：**B8 不看 R1 的「新增」**。夹具不是 R1 的一部分（R1 只扫
> `glTF-Sample-Assets/Models`），所以本批的正确信号是「R1 全量数字一个不变」，
> 而「splat 画对了」由上面 7 条夹具契约负责。

> **2026-12-13 补充（收尾后实测）**：这条「零迁移」判据的执行方式在本批交付时是
> **构造性**的（当时误以为基线不存在）。收尾后核实基线一直在，并补了全量实证 ——
> 见 §13。那里给出三重证据：空批次根本不建 `SplatPass`（构造）、315 项与 B1 之前
> 的旧基线逐字节一致（实证）、同代码两次全量 418 项里 417 项逐字节相同（复现）。

---

## 6. 分批与执行顺序

| 步 | 内容 | 可独立验收 |
|---|---|---|
| **B8-a** ✅ | 夹具生成脚本 + `gltf_splat.rs` 导入 + 校验拒绝表 + 回退渲染（复用 `PointList`，每个 splat 画 1 像素） | **已完成（2026-12-12）**：`scripts/gen_splat_fixtures.py` 生成 **14 个夹具**（5 个合法 + 1 个 `lin` 颜色空间 + 8 个拒绝）；`gltf_splat.rs` 628 行负责读属性 + 8 条校验；`AssetExtensions::splats` 落点；**`import_mesh` 一行未改**（`POSITION` 是标准语义，点云回退白拿）。判据 **16 条**（6 单元 + 10 集成）：五档逐值相等、`extensionsRequired` 能过、8 条违规各映射到自己的拒绝变体、零迁移、回退点云还在 |
| **B8-b** ✅ | splat pass（实例化 quad + 片元高斯 + 3σ 截断）+ CPU 排序（含分桶降级）+ 预乘前向合成 | **已完成（2026-12-13）**：`r3e_core::splat` 数学 + `r3e-render/splat.rs` pass + `splat.wgsl`；判据 **22 条**（14 单元 + 5 收集 + 3 像素），见 §11 |
| **B8-c** | SH 1–3 阶方向性 + 两种 `colorSpace` | SH 方向性 + 颜色空间 2 条判据 |

先 a 后 b 的理由：a 阶段就能把「属性读对、坐标系换对、违规拒绝」全部锁死，
b 阶段只剩数学；反过来先写渲染，一旦图不对就分不清是数据错还是投影错。

### B8-a 实施记录（三个坑，都是实测出来的）

1. **`invalid semantic name` 会挡住严格校验。** 带前缀的属性名让 `Semantic::checked`
   返回 `Checked::Invalid`，`gltf::Gltf::open` 直接失败：
   `attributes["<invalid semantic name>"]: Invalid value`。这条错误串**不在**
   `load_after_strict_failure` 的 recoverable 列表里，资产根本进不来。修法是给判据加
   一条 `strict_err.contains("invalid semantic name")` —— 收得足够窄（别的
   `Invalid value` 照旧拒绝），且样本内 153 个模型 **0 个**带未知语义，对现有资产零影响。
2. **`Primitive::attributes()` 是雷。** 它在 `Checked::Invalid` 上 `unwrap()` panic。
   本仓全仓 0 调用点，B8-a 也一个都没新增（属性下标全从 JSON 取）。这条要写进「不能新增」
   的禁忌清单。
3. **夹具的 scale 会被 `unorm8` 卡在 1/255 精度上。** `0.2 → 51/255` 恰好，`0.05 →
   13/255 = 0.050980`；测试里写 `0.05` 就会差 1e-5。期望值表必须按**量化后的精确值**写，
   而不是按脚本里那句 `splat(scale=(0.2, 0.05, 0.05))`。

---

## 7. 风险与回滚

| 编号 | 风险 | 判据/处置 |
|---|---|---|
| R1 | `gltf` crate 对未知 attribute 语义可能**直接报错**（不只是跳过） | **已实测（B8-a）**：不是「跳过」也不是「panic」，而是**严格校验失败** —— `attributes["<invalid semantic name>"]: Invalid value`。处置：`gltf_strict_repair` 的 recoverable 判据加这一句（收得很窄），样本内 0 个资产带未知语义 → 零影响。另注：`Primitive::attributes()` 会在 `Checked::Invalid` 上 panic，本仓 0 调用点，**不能新增** |
| R2 | 扩展在 `extensionsRequired` 里导致严格校验失败 | **已实测**：报 `Unsupported extension: KHR_gaussian_splatting`，落进已有的 `load_after_strict_failure` 分支，**白名单不用改**。判据 `required_extension_still_imports` 钉住 |
| R3 | 每帧 CPU 排序 + 上传在万级 splat 上掉帧 | 超阈值时**降级为等距分桶**（1024 桶，桶间从远到近、桶内保持原序），仍 O(n) 且粗粒度 back-to-front 不丢；打 warn 注明「分桶，桶内未排序」。**不退回「不排序」，那会推翻顺序相关性**（拍板 2026-12-12） |
| R4 | 极端拉伸时 `Σ'` 接近奇异，quad 尺寸爆掉 | 特征值钳到 `[1e-6, 1e4]`；quad 最大边钳到 2× 屏幕尺寸 |
| R5 | 混合必须在 HDR 目标里做，但 HDR pass 已被 PBR 用完 | splat 单独一个 pass（清屏 + 只画 splat），本批**不支持**与三角形几何交织；写进「未做」 |
| R6 | 零迁移被 `AssetEntry` 新字段破坏 | `splats` 默认空 + 渲染侧 `if !splats.is_empty()` 分支；判据是 §5 最后一行（R1 数字一个不变） |

回滚点：B8-b 若判断失误，退回 B8-a 的「点云回退渲染」——那也是规范允许的降级形态，
不算交付失败。

---

## 8. 明确未做（写在这里，避免下次被当成已完成）

- **splat 与三角形几何的前后交织**：两套渲染假设不兼容（一个顺序相关、一个乱序），
  要做需要把整个 pass 改成「按深度分箱」。本批只支持「场景里只有 splat」。
- **`EXT_gaussian_splatting_kernel_customShape` 等后续扩展**：规范里已经预留
  `extensions` 嵌套位，本批只认 `kernel = ellipse`。
- **GPU radix sort / tile-based 合成**：量级不够。
- **splat 的阴影/受光**：splat 是 display-referred、不走 PBR 光照，这是规范决定的。
- **编辑器面板 / 脚本命令**：本批只到「能导入、能画对」，不进脚本层
  （与 B6 `materials_variants` 同口径）。

---

## 9. 门禁配平预估

| 项 | 变化 |
|---|---|
| `cargo test` 条数 | +约 12（导入 4 / 拒绝 7 / 零迁移 1）+ 渲染判据（若做成 `r3e-app` 集成测试再 +5） |
| `commands` / `rpc` | **不变**（不碰命令面） |
| `invariants` | **不变**（本批不引入新的场景不变量） |
| 单文件 800 行 | `gltf_splat.rs` 预计 500–700；渲染侧新增 `splat_pass.rs`（贴顶风险高，需预留拆分） |
| 依赖 | 不新增（排序用 `sort_unstable_by`，无 radix 库） |

---

## 10. 拍板结论（2026-12-12 已定，可据此开工）

| # | 项 | 结论 |
|---|---|---|
| 1 | 夹具范围 | **五档一次做完**（single / pair / aniso / quantized / sh）。理由：`quantized` 与 `sh` 是两条独立风险，晚做只是把发现问题推后 |
| 2 | 排序量级降级 | **优先分桶，不退回「不排序」**：超阈值切 1024 个等距桶，桶间远→近、桶内保持原序，仍 O(n)，粗粒度 back-to-front 完整保留；打 warn 注明「分桶，桶内未排序」。原始 50k 仍是拍的数，B8-b 写基准测实际耗时后可在 20k–50k 间调整 |
| 3 | pass 边界 | **接受**「splat 单独一个 pass、不与三角形几何交织」，已写进 §8「明确未做」；回滚点即 B8-a 的点云回退形态 |

> 三条都已落进正文（§2 / §3.3 / §7 R3 / §8），本节只作决议索引。

---

## 11. B8-b 实施记录（2026-12-13 已完成）

| 步 | 内容 | 判据 |
|---|---|---|
| **B8-b** ✅ | splat pass（实例化 quad + 片元高斯 + 3σ 截断）+ CPU 排序（含分桶降级）+ 预乘前向合成 | 投影几何 / 各向异性 / 排序 / 合成 / 颜色空间 共 **22 条**（14 单元 + 5 收集 + 3 像素） |

### 11.1 落点与分工

投影数学**全部在 CPU**，着色器只做 quad 与高斯：

- `crates/r3e-core/src/splat.rs`（新）：`SplatCloud` / `SplatColorSpace` / `SPLAT_SH_TOTAL`
  从 `r3e-asset` **搬到这里**（渲染层只许依赖 core，`MeshProvider::mesh_splats` 要返回它），
  加投影 `project_covariance`（`Σ = L·R·diag(s²)·Rᵀ·Lᵀ` → 透视雅可比 → 像素 2×2 逆协方差
  → 3σ 半边）、`sort_far_to_near[_with]`（全排序 / 分桶降级）、`srgb_to_linear`。
- `crates/r3e-render/src/splat.rs`（新）：`collect_splats`（场景 → 屏幕实例，纯 CPU）+
  `SplatPass`（一条管线、一份 16 字节 uniform、实例缓冲）+ `prepare_splats` / `encode_splats`。
- `crates/r3e-render/src/splat.wgsl`（新）：实例化 quad（6 顶点 / 实例）、
  `w = exp(-0.5·dᵀAd)`、`w < exp(-4.5)` 丢弃、输出预乘 `(c·α, α)`。

**为什么把数学全放 CPU**：quad 尺寸（3σ）与丢弃阈值（`exp(-4.5)`）必须同源 ——
一个跑偏就会出现硬切口或空边。放 CPU 上两者能用同一条单元判据钉住
（`the_three_sigma_boundary_carries_exactly_the_cutoff_weight`），着色器里只剩
一次 2×2 乘法和一次 `exp`。

### 11.2 四个实施期才暴露的决定

1. **`SplatCloud` 必须搬家到 core。** 原本在 `r3e-asset::asset_types`，但
   `r3e-render` 的 allow 表只有 `r3e-core`（`xtask/dep_rules.json`），而 splat 数据要经
   `MeshProvider` 传给渲染层。搬到 `r3e_core::splat` 后，`r3e_asset` 侧只留一行
   `pub use`，既有路径与判据一个没改。
2. **`MeshProvider::mesh_splats` 返回切片而不是 `Vec`。** 渲染层每个可见节点每帧问一次，
   `Vec` 会让「没有 splat 的资产」（即全部 153 个模型）在热路径上白分配。默认实现
   `&[]`，FBX / 程序化 / 物理侧的四个实现一行都不用改。资产侧靠**导入末尾按 `mesh`
   稳定排序** + `partition_point` 二分出连续一段。
3. **`SplatCloud` 多一个 `mesh: u32`。** 一个资产里可能只有某个 mesh 的某个 primitive
   带这个扩展，只按资产取会让同资产的其他 mesh 跟着画一遍。
4. **渲染 pass 用 `LoadOp::Load` 而不是清屏（与 §3.4 的初稿不同）。** 初稿写「每帧清一次
   目标」，实施时发现清屏会把同帧已画的三角形整片抹掉；而「只画 splat」的场景里
   `Load` 读到的正好就是主通道清过的背景色，两种口径在支持范围内结果相同，但 `Load`
   在「三角形 + splat 混排」时不会毁掉已有画面。位置也定在 **3D 链路最末端**
   （edge 之后、composite 之前）：splat 是 display-referred 的，不该被雾 / 遮蔽 / 描边改写。

### 11.3 排序：分桶是真的（且判据能抓）

`sort_far_to_near_with` 的 `full_limit` 可注入，判据用 `full_limit = 1` 强制走分桶路径，
断言「远桶先出、同桶内保持原序」以及**桶序号单调不增**。真实阈值仍是 50k（拍的数），
超阈值时打一条 warn 注明「分桶，桶内未排序」——不退回「不排序」，那等于推翻顺序相关性。

### 11.4 判据 22 条

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-core::splat_tests`（单元） | 14 | 3σ 半边解析值（`3·138.564` px，±0.5%）、长短轴 1:0.25 → 逆方差比 **16**、旋转 90° 主轴换向、3σ 边界权重恰为 `exp(-4.5)`、等距稳定排序、分桶保序、sRGB 分段传递 |
| `tests/splat_collect.rs`（CPU 收集） | 5 | 远→近、节点放大 2 倍 → 半边翻倍（协方差传播）、节点右移 → 中心 538.6 px、隐藏节点零贡献、无 splat 场景零工作 |
| `tests/splat_pass.rs`（headless GPU 像素） | 3 | 包围盒中心 ≤1.5 px、边长 ±6%、3σ 外**逐字节等于清屏值**、重叠区等于手算的 over 合成（±0.02）、对调绘制顺序后颜色必须变 |

> 像素判据要 `Rgba16Float` 读回 + `f16_to_f32` 解码；没有 adapter 的机器整组跳过
> （与 `god_rays_pass.rs` 同口径）。

### 11.5 一个差点写错的地方（记下来）

像素判据第一次跑出来红色只有期望的一半：`0.25` vs `0.5`。原因是**参考实现写反了**——
`C = Σ c_i·α_i·Π_{j<i}(1−α_j)` 里的 `j<i` 指的是「比 `i` **更近**（更晚画）的那些」，
所以手算时必须**从最后画的往回走**累加透射积，而不是顺着画序累加。GPU 侧一直是对的：
`src = One, dst = OneMinusSrcAlpha` 按远→近画，本来就给出正确的 over 合成。
**教训：合成式的下标方向，光看符号会读反。**

### 11.6 明确未做（B8-b 新增两条）

- **同一 splat 资产在场景里放两份只画一份**：`collect_splats` 按 `MeshRef` 去重（splat 的
  世界变换已在导入时烘进位置），多个节点共享同一 mesh 时画的是资产里那几团。
  要支持「摆放两次」得把烘进去的节点变换拆出来，属另一批。
- **splat 不吃雾 / 遮蔽 / 描边**：见 11.2 第 4 条，这是「display-referred」的必然结果。

---

## 12. B8-c 实施记录（2026-12-13 已完成，B8 收尾）

| 步 | 内容 | 判据 |
|---|---|---|
| **B8-c** ✅ | SH 1–3 阶方向性求值（含节点旋转与 Z 镜像）+ 两种 `colorSpace` 的**正确合成顺序** | 新增 **10 条**：单元 6（基函数常量 / 阶数门控 / 方向符号 / 镜像 + 旋转 / 钳制 / 求值不分空间）+ 收集 2（相机侧改变颜色、两种空间分组）+ 像素 1（先混合后解码）+ 跨实现对账 1（Python 独立实现 5 个方向）。**B8 合计 51 条** |

### 12.1 一个**规范 MUST** 把 B8-b 的实现推翻了

规范原文（`colorSpace` 一节）：

> all intermediate rendering steps (including but not limited to alpha blending)
> MUST be performed before any color gamut or transfer function conversions.

B8-b 的做法是「逐 splat 先 `srgb_to_linear`，再在线性 HDR 里合成」——**违反这条 MUST**。
两种做法在同一份数据上的读数差到 0.16（见 `srgb_blends_before_decoding`），
不是可以糊过去的量级。

于是 B8-c 把合成拆成两段：

1. **splat 目标**（`Rgba16Float`，与视口同尺寸）：颜色**留在声明空间**里做预乘前向合成；
2. **resolve**（`splat_resolve.wgsl`）：逐像素「反预乘 → 解码 → 重新预乘」over 到线性 HDR。

反预乘看着危险（`alpha≈0` 时除法会炸），但输出要再乘回 alpha，分母用 `1e-5` 兜底
就够；数学上也站得住：前向合成累加出的 alpha 恰好是 `1 − Π(1−α_i)`（望远镜求和），
所以 `rgb/alpha` 正是规范意义上「合成后的颜色」。

### 12.2 为什么用动态偏移而不是两次 `write_buffer`

两种 `colorSpace` 要两个 uniform 值。`queue.write_buffer` 是全帧一次性提交的，
两组共用同一偏移时后写的必然覆盖先写的（编码器执行时只看最终内容）。
所以 resolve 的 uniform 开成两个槽、走 `has_dynamic_offset`，按空间选槽位；
槽步长 256 是 `min_uniform_buffer_offset_alignment` 的下限，用 `const _: () = assert!(..)`
在编译期钉住。

### 12.3 混合色空间：切连续段，段间顺序正确（2026-12-13 修订）

一张目标只有一个空间语义，所以必须跨空间分段。但**怎么分**决定了顺序对不对：

- **B8-c 的做法（已废弃）**：按 `colorSpace` 归并成两组，组内正确、组间是「先 Lin 后 Srgb」
  这种与深度无关的固定次序。两个空间在深度上交错时，中间的 splat 会盖住最近的。
- **现在的做法**：按全局远→近序列切成**同 `colorSpace` 的连续段**（AB A 就是三段）。
  段内仍在声明空间里合成；段间按段的先后 over 到显示域目标，而段的先后**就是**全局顺序。

为什么这样就够了：预乘 over（Porter–Duff）满足**结合律**，
`A over (B over C) = (A over B) over C`。所以「每段各算一次、段间按顺序累加」与
「全部数据一次算完」结果相同 —— 段内拿到的子序列是全局顺序的子序列，两头都正确。

段数有上限 `MAX_SPLAT_SEGMENTS = 64`：两种空间在两团完全重叠的 splat 上高频交替时，
段数会线性膨胀到条数级别，而每段两个 render pass。超限就并回「每空间一段」，
并把 `SplatStats::cross_space` 标成 `Grouped` —— **降级是可观测的**，不是沉默的近似
（`Single` / `Segmented` / `Grouped` 三态；`SplatStats::segments` 同时报出段数）。

`SplatStats::passes` 也跟着改成真实的 pass 数（`segments * 2 + 1`，空表时 0），
原来那个「有 splat 就是 1」的读数在分段之后已经没有意义。

### 12.4 SH：旋转系数等价于反向旋转求值方向

规范说 "coefficients SHOULD be transformed by the rotation component of the global
transformation matrix"，并注明「通常用 Wigner-D 矩阵」。但每一阶 SH 在旋转下封闭，
所以 **`f(R·x)` 与「用 Wigner-D 转系数后再求值」是同一个函数**。于是：

- 导入时把 primitve 节点的世界旋转（**glTF 轴、不镜像**）存进 `SplatCloud::sh_rotation`；
- 求值时把「相机 → splat」的方向先从引擎轴转回 glTF（Z 取反），再乘逆旋转进局部系。

好处是零截断误差（不是近似）、成本只有一次四元数乘。代价是每条 splat 每帧算一遍 ——
16 个系数的点积，5 万条也就毫秒级。

`sh_basis` 的槽序与导入端的打包顺序严格一致（0 阶 1 槽、1 阶 3 槽、2 阶 5 槽、3 阶 7 槽），
`degree` 之外的槽恒为 0，所以「阶数门控」不需要调用方再做一次。

### 12.5 判据

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-core::splat_tests` | 19（新增 6，替换 1） | 轴向上的解析取值（`+z` 时 `2z²−x²−y²=2`、`+x` 时 m=0 项反号）、`degree` 之外全 0、`0.5 ± 0.4886` 的正负两侧、**Z 镜像**（漏了会「从背面看亮」）、节点绕 y 转 90° 后 `m=0` 项失效、零四元数回退单位旋转、`[0,1]` 钳制 |
| `r3e-render/tests/splat_collect.rs` | 9（新增 2） | 相机换到 −z 侧颜色必须从 0.9886 翻到 0.0114；两种 `colorSpace` 在深度上交错时必须切成三段（`[Lin, Srgb, Lin]`、`cross_space == Segmented`）；128 条高频交替时超 `MAX_SPLAT_SEGMENTS` → 并成 2 段且 `cross_space == Grouped`、各段内半边单调不减 |
| `r3e-render/tests/splat_pass.rs` | 5（新增 1） | `srgb_blends_before_decoding`：同一份数据两种空间的读数差 > 0.1，且 sRGB 读数离「先解码后混合」的值 > 0.1；`nearer_splat_wins_across_color_spaces`：三段 `Lin/Srgb/Lin` 各 α≈1，中心读数必须 ≈ `0.25`（最近的 Lin），与「按空间归并」会得到的 `0.0331` 差 > 0.15 |
| `r3e-asset/tests/gltf_splat_import.rs` | 11（新增 1） | `splat_sh3.gltf` 的 5 个方向颜色 vs **Python 的独立实现**（两边零共享，错法不会一样） |

> 特意不用纯黑 / 纯白做 `srgb_blends_before_decoding` 的输入：`0` 与 `1` 是 sRGB 曲线的
> **不动点**，用端点会让「先解码」与「后解码」算出同一个数，判据就没有分辨力了。
> 用 `0.05 / 0.95` 才能把两种实现拉开 0.16。

### 12.6 明确未做

**无。** B8-c 当初在这里只挂了一条「跨组顺序，见 12.3」，2026-12-13 已按切连续段收口
（12.3）；同日 A-1 又把 `lin_rec709_display` 的独立映射补完（12.7）。本方案至此可以归档。

仍在的近似不是「没做」，而是**写在 §12.3 与 §A-15「已知限制」里的口径边界**：
splat 不与三角形几何交织、不吃雾 / 遮蔽 / 描边、同一 splat 资产摆两份只画一份 ——
三条都是「换了渲染范式」的必然结果，不是欠账。

---

## 12.7 A-1：`lin_rec709_display` 的独立映射（2026-12-13 已做）

**问题**：规范只说最终 `C` "MUST be either clamped or tonemapped in an implementation-specific
manner"。B8-c 把 splat 解码成线性后写进**场景 HDR**，与三角形共用 composite 的曝光与
色调映射 —— 于是同一份 splat 数据在 `exposure = +2 EV` 时会跟着变亮，`tonemap = ACES`
时会被压一次。而 `colorSpace` 的两种取值都是**显示空间**的读数：splat 的颜色是资产给定的
「屏幕上该有多亮」，不是场景辐亮度，本就不该进这条曲线。

**做法**：把显示域做成一张独立图层，`composite` 画完再叠。

| 步 | 之前（B8-c） | 现在（A-1） |
|---|---|---|
| 合成 | `target`（声明空间）→ resolve → **场景 HDR** | `target`（声明空间）→ resolve → **`display` 目标**（解码后、钳到 [0,1] 的预乘色） |
| 叠加 | 由 composite 一起色调映射 | composite **之后**，`splat_overlay.wgsl` 用 (One, OneMinusSrcAlpha) over 到最终视图 |
| 受谁影响 | 曝光 / 色调映射 / 泛光 | 都不受（显示域即最终读数） |

**代价（写清以便将来判读）**：

1. splat 不再参与泛光 —— 泛光是按场景辐亮度算的，对显示域内容套用本来就不成立；
2. splat 不再被 FXAA 处理（它在 FXAA 之后）—— 高斯核本身就是软的，影响可忽略；
3. 叠加发生在 `postfx.render` 之后、文本 / UI 之前，所以层次仍是「场景 → splat → 文本 → UI」。

**判据**（`crates/r3e-render/tests/splat_display_domain.rs`）：
- 真跑 `PostFxPass` 三档（0 EV / +2 EV / +2 EV + ACES），splat 像素逐 LSB 不变；
- 同一帧的背景像素**必须**变（否则「不变」只是因为 composite 没生效）；
- 分辨力：按旧顺序算出来的值差 > 0.2（`tonemap(expose(c, 2.0), mode)`）；
- 结构守卫：`frame.rs` 里 `encode_splats(` 必须出现在 `postfx.render(` 之后，
  且 `splat_pass.rs` 不许再出现 `postfx.hdr_view()`。

**R1 影响**：零，且已实测。样本里没有任何 splat 资产，改完跑全量 `20261213-123000`：
345 变体 / 418 产物 / **逐字节一致 418** / 超差 0 / 新增 0 / 缺失 0 / 错误 0。

---

## 13. 收尾之后：基线其实在，且 418/418 可复现（2026-12-13）

B8 三批交付时，本文 §3 与 §5 一直写着「R1 在这件事上没有意义 / 正确信号是一个新记录
都不该有」。收尾后回头查了一次，**结论要改**：`glTF-Sample-Assets/screenshot/snapshot`
一直都在（397 项 = 329 PNG + 68 GIF），此前判断「基线缺失」是查错了层级 —— 查的是仓库
根的 `screenshot/`，而基线在样本目录下。于是 B8 的零迁移不必只靠构造性论证，可以补上
全量实证。

### 13.1 全量数字（345 变体 → 418 产物）

| 项 | 值 |
|---|---|
| 变体成功 | **345 / 345（100%）** —— B0+B7 之前失败的 16 个变体现在全部出图 |
| 产物总数 | 418（345 PNG + 73 GIF） |
| 对旧基线（B1 之前） | 315 逐字节一致 / 4 容差内 / 78 超差 / 21 新增 / 0 缺失 / 0 错误 |

**21 项新增全部是压缩格式变体**，与 B8 无关：`KTX-BasisU` 6、`Meshopt` 8、`Quantized` 5、
`GLB` 1、`KTX-ETC1S-Draco` 1。它们对应的是 §A-13/§A-14 记录的「从加载失败变成出图」。

**78 项超差全部能归因到已交付批次**，逐项核过（不是抽样）：

| 批次 | 模型（项数） | 合计 |
|---|---|---|
| B1 漫透射 | DiffuseTransmissionTeacup(2)、DiffuseTransmissionPlant(4)、DiffuseTransmissionTest(2)、TrafficCone(2)、CompareBaseColor(2)、MandarinOrange(1) | 13 |
| B2 retroreflection / specGloss | SpecGlossVsMetalRough(2) | 2 |
| B3 `COLOR_0` / `TEXCOORD_1` | BoxVertexColors(3)、VertexColorTest(3)、MultiUVTest(2) | 8 |
| B4 scatter | ScatteringSkull(2)、ScatterTest(2)、ScatterPlant(4)、ScatterAnemone(4) | 12 |
| B5 动画语义 | PotOfCoalsAnimationPointer(4)、AnimationPointerUVs(4)、MorphStressTest(4)、InterpolationTest(2)、AnimatedMorphCube(1) | 15 |
| B6 visibility | CubeVisibility(4)、NodeVisibilityTest(2) | 6 |
| B7 压缩解码 | ChronographWatch(6)、CarConcept(4)、MeshoptCubeTest(2) | 12 |
| P1-B 扩展贴图槽位 | SheenChair(2)、ChairDamaskPurplegold(2)、SheenWoodLeatherSofa(2)、IridescentDishWithOlives(4) | 10 |

最大单点是 `BoxVertexColors` 35.6% —— 纯 `COLOR_0` 模型、无任何扩展，正是 B3 之前
「顶点色被忽略」的量化后果。逐个查过 `extensionsUsed` 后没有一项落在「不该变」的模型上。

### 13.2 新基线：418 项，复跑 418/418 逐字节一致

用本次全量产物把 `snapshot/` 重冻（397 → 418 项，旧基线备份为 `snapshot.bak-20261213`），
紧接着**再跑一次全量**验证：

```
总计 418 | 逐字节一致 418 | 容差内 0 | 超差 0 | 基线不可复现 0 | 新增 0 | 缺失 0 | 错误 0
```

这同时钉住两件事：79 项 B1–B8 的累积视觉变化被新基线**显式承认**（不再是「历史噪声」），
且新基线在相同抓图条件下**完全可复现** —— 以后任何 fail 都是真回归。

### 13.3 B8 零迁移的三重证据

| 层次 | 证据 |
|---|---|
| 构造 | `prepare_splats` 在 `batch.is_empty()` 时早退，`SplatPass` 只在真有实例时才 `new`；`encode_splats` 是 `if let Some(pass)`，从未创建过 → 对 153 个非 splat 模型，渲染指令序列与 B8 前**逐条相同** |
| 实证 | B8 之后的代码跑出的 418 项里，**315 项与「B1 之前的旧基线」逐字节一致** —— B8 若污染了通用渲染路径，这 315 项绝大部分会被打破 |
| 复现 | 同一份代码连续两次全量，418 项里 **417 项逐字节相同**（例外见 13.4） |

### 13.4 两条要记住的残留

1. **抓图工具硬编码 `target/debug/r3e.exe`**：默认 `target` 损坏后构建改道
   `CARGO_TARGET_DIR=E:/r3e-tgt`，`r1_capture` 仍去仓库内找 → 345 个变体全部「启动 r3e 失败」，
   而日志里只有一行 `[3/4]` 之后的失败摘要，看起来像资产问题。已加 `r3e_bin()`：
   `R3E_BIN` → `CARGO_TARGET_DIR`（相对路径按仓库根解析）→ 默认 `target`，三级优先，
   不设环境变量时行为与原来一致。
2. **`AnimatedMorphCube_glTF.gif` 第 5 帧在满载并发下偶发不同**：4 次独立测量里 3 次完全
   相同（含与旧基线一致），只有 1 次该帧 max 72 / 坏点 18%，其余 11 帧逐字节相同。
   与 `--fixed-dt` 无关（headless 下 dt 被强制为 `HEADLESS_FIXED_DT`），与并发度相关
   （`parallel = min(核数, 4)` 是硬编码）。本轮未修，因为复跑已全绿、复现率约 1/4 且只
   影响一帧；若日后它开始频繁出现，再按 `animated_models.txt` 的说明登记豁免，或把该帧
   的相位从关键帧边界挪开。
