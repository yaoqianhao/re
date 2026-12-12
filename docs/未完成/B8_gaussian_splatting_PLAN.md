# B8 方案：`KHR_gaussian_splatting`（3D 高斯点云）

> 日期：2026-12-12
> 状态：**方案待拍板**（B7 已完成并提交 `318795b` / `22f71d8`）
> 上游规范：`KhronosGroup/glTF/extensions/2.0/Khronos/KHR_gaussian_splatting/README.md`
> 相关文档：`全套glTF渲染对齐路线图.md`（B8 行）、`glTF未接入能力清单.md`

---

## 0. 为什么先写方案、不先写代码

B8 与 B0–B7 有一个根本区别：**前七批都是「同一套渲染范式里补能力」**，判据统一落在 R1
像素回归上；B8 是**换一套渲染范式**（点云 → 每点一个各向异性高斯椭球 → 屏幕空间椭圆
→ 深度排序 → 前向合成），而且：

1. **仓库里一个 splat 资产都没有**（153 个模型逐个 grep `gaussian` / `splat` 全为 0，
   `extensionsUsed` 也 0 命中）。R1 全量回归在这件事上**完全不可用** —— 没有任何基线可比。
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
| 可依赖的像素基线 | **无** —— R1 在这件事上没有意义 |

**结论：必须自建夹具。** 三档，逐步加严：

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

### 4.1 为什么必须走原始 JSON

`gltf` crate 1.4 的属性枚举里没有 `KHR_gaussian_splatting:*` 这些语义
（与 `KHR_materials_variants`、`KHR_animation_pointer` 同一情况）。所以：

- 用现成的 `gltf_ext_json`（原始 `serde_json::Value`）读 primitive 的扩展对象；
- 用 `gltf_quantization` 已有的 **raw accessor 解码**（snorm8/16、unorm8/16 都在里面）
  按 accessor 下标直接读，
- 复用一个 helper：`read_attribute_raw(pim_index, semantic) -> Vec<...>`，与
  `gltf_variants::part()` 的取法一致。

### 4.2 数据落点

```rust
// asset_types.rs 新增（不动 MeshAsset，避免污染三角形管线 → 零迁移）
pub struct SplatCloud {
    pub name: String,
    pub node_path: String,
    pub positions: Vec<[f32; 3]>,   // 已过 geometry_to_world（与 mesh 同口径）
    pub rotations: Vec<[f32; 4]>,   // 已归一到引擎坐标系（同 mirror_rotation）
    pub scales: Vec<[f32; 3]>,      // 线性
    pub opacities: Vec<f32>,        // 0..1
    pub sh: Vec<Vec<[f32; 3]>>,     // 按阶打包，长度 1/4/9/16
    pub sh_degree: u8,              // 0..3
    pub color_space: SplatColorSpace,
}
pub struct AssetEntry { ..., pub splats: Vec<SplatCloud> }   // 默认空
```

`AssetEntry` 加字段是纯增量：现有资产该字段恒为空，渲染侧不进入 splat 分支 → 零迁移由构造保证。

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

---

## 6. 分批与执行顺序

| 步 | 内容 | 可独立验收 |
|---|---|---|
| **B8-a** | 夹具生成脚本 + `gltf_splat.rs` 导入 + 校验拒绝表 + 回退渲染（复用 `PointList`，每个 splat 画 1 像素） | 「导入对、位姿对、不崩」；6 条导入/拒绝契约 |
| **B8-b** | splat pass（实例化 quad + 片元高斯 + 3σ 截断）+ CPU 排序 + 预乘前向合成 | 投影几何 / 各向异性 / 排序 / 合成 4 组判据 |
| **B8-c** | SH 1–3 阶方向性 + 两种 `colorSpace` | SH 方向性 + 颜色空间 2 条判据 |

先 a 后 b 的理由：a 阶段就能把「属性读对、坐标系换对、违规拒绝」全部锁死，
b 阶段只剩数学；反过来先写渲染，一旦图不对就分不清是数据错还是投影错。

---

## 7. 风险与回滚

| 编号 | 风险 | 判据/处置 |
|---|---|---|
| R1 | `gltf` crate 对未知 attribute 语义可能**直接报错**（不只是跳过） | B8-a 第一步就试 `Primitive::attributes()`；若报错，走 `gltf_strict_repair` 加一类可回退错误（与 `Unsupported extension` 同路） |
| R2 | 扩展在 `extensionsRequired` 里导致严格校验失败 | 复用 `load_after_strict_failure`，把 `KHR_gaussian_splatting` 加进可回退白名单 |
| R3 | 每帧 CPU 排序 + 上传在万级 splat 上掉帧 | 阈值：> 50k 时降级为「不排序 + 单 pass 靠 z 近似」（画面变差但可控），并打一条 warn |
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

## 10. 拍板项（待你确认）

1. **夹具范围**：先做 §2 五档里的前三个（single / pair / aniso），还是五档一起来？
   （建议五档一起 —— `quantized` 与 `sh` 是两条独立的风险，晚做只是把发现问题的时点推后。）
2. **排序量级阈值**（R3 的 50k）是否接受？真实资产我们没有参考量级，这个数字是拍的。
3. **是否接受「splat 单独一个 pass、不与三角形几何交织」**（§8 第一条）作为本批边界。
