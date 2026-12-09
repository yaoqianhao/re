# PBR 光学系统现状与完整化规划

> 日期：2026-12-08　｜　性质：基于代码实证的现状盘点 + 后续规划
> 范围：`E:/re` 引擎（core 数据 / shader 光照 / 反射系统 / 后处理）
> 关联：`docs/已完成/PBR材质系统缺口与修复方案.md`（G1–G7）、`docs/已完成/G4反射系统实施方案.md`（P1–P4）、`docs/已完成/PBR系统查缺补漏归档.md`

## 1. 当前光学系统全景（代码实证）

### 1.1 光照模型

`shader.wgsl::fs_main` 的最终颜色 = 直接光 + 局部光 + 环境项：

| 项 | 实现 | 位置 |
|---|---|---|
| 直接光漫反射 | Lambert `kd × albedo / π`，`kd=(1-F)(1-metallic)` | `fs_main` |
| 直接光镜面 | Cook-Torrance：GGX 分布 + Smith 几何 + Schlick 菲涅尔 | `distribution_ggx` / `geometry_smith` / `fresnel_schlick` |
| 阴影 | CSM 多级方向光阴影 + PCF，局部光点/聚光阴影 | `shadow_factor` / `local_shadow_factor` |
| 局部光源 | 点光 / 聚光，含衰减与光锥，最多 N 盏 | `local_lighting` |
| 环境漫反射 | 9 项球谐（Lambert 卷积），或常数 ambient | `env_irradiance` |
| 环境镜面 | Karis 解析近似（`env_brdf`）或预滤波 cubemap 按 roughness 选 mip | `probe_specular` |
| 区域反射 | 最多 8 个局部探针混合 + 全局兜底 | G4-P1 |
| 运行时捕获 | 探针六面 RTT + GPU compute 卷积 | G4-P2 |
| 平面反射 | 最多 4 面镜像 RTT + obliqueness + 材质过滤 | G4-P3 |
| 反射增强 | 漏光钳制 / 掠射增强 / 捕获相位抖动 | G4-P4 |
| 后处理 | 曝光 + Reinhard/ACES tonemap + FXAA + bloom + 雾 / 体积雾 / God Rays | `postfx.wgsl` |

### 1.2 材质模型

- 5 个贴图槽：albedo / normal / roughness / occlusion / emissive（`TEXTURE_SLOTS`）
- 通道复用：metallicRoughness 合并图 B 通道、AO 合并、emissive A 遮罩、normal A 视差
- MDEX D1–D6 动态材质：12 通道 + 触发时刻 + uv 变换 + 色相旋转 + 换边特效
- 场景材质表 `materials[]` + 节点 `materialRef` + 物件级 `SurfaceMaterial` 覆盖
- UV scale / offset / rotation，各向异性过滤 + mipmap

### 1.3 物理正确性的现状判断

**已经正确的部分**：Cook-Torrance 微面元模型、能量守恒形式（kd 含 1-metallic）、菲涅尔、金属/非金属 F0 区分、HDR 线性工作流 + ACES、预滤波 IBL 的 split-sum 近似。

**明确是近似/缺口的部分**（按影响排序）：

1. **漫反射只有 Lambert**：真实材质多用 Disney/Burley diffuse（含粗糙度依赖与 retroreflection），当前 `kd × albedo / π` 对粗糙表面偏亮、边缘偏暗。
2. **多散射能量损失**：GGX 单次散射在高粗糙度下丢失能量，缺 multi-scattering 补偿项（Kulla-Conty）。
3. **IBL 漫反射用 SH9**：9 项球谐（l≤2）对高频环境（如室内窗格）失真明显，且可能负值被 clamp 后能量不守恒。
4. **BRDF 解析拟合精度**：Karis 移动近似在低粗糙度 + 掠射角下误差可见。
5. **平面反射单层**：无多重反弹（见 `G4P3双镜面对面实验记录.md`）。
6. **材质参数不完整**：缺 clearcoat / sheen / transmission / anisotropy / IOR / specular level 等扩展参数。
7. **G5 编辑器 GUI**：材质可视化编辑未做（方案原 G5）。
8. **G7 内联材质贴图槽**：`ObjectDesc.material` 只有标量覆盖，无内联贴图路径。

## 2. 规划原则

1. **零迁移优先**：新增字段全 `#[serde(default)]`，老场景逐像素一致（沿用 G4 六条零迁移原则）。
2. **物理正确性按收益排序**：先补影响大、成本低的，再上高成本特性。
3. **不重复造轮子**：G4 反射系统已覆盖原方案 G4（动态/区域探针），规划中不重复。
4. **每期独立可验收**：CPU 单测 + shader naga 校验 + 固定相机对比截图 + 全量测试。
5. **契约先行**：任何 uniform 追加必须末尾追加、断言同步、parity shader 双仓一致。

## 3. 分期规划

### 第一阶段：物理正确性补齐（低~中成本，高收益）

| 项 | 做法 | 验收 |
|---|---|---|
| **PBR-1 多散射能量补偿** | IBL 镜面项加 Kulla-Conty 近似补偿，消除高粗糙度下能量损失 | 高粗糙度金属球对比，暗部提亮但不超能量 |
| **PBR-2 Disney 漫反射** | 用 Burley diffuse 替代 Lambert，加粗糙度依赖；SH 辐照度按新模型重投影 | 粗糙非金属球边缘过渡更自然 |
| **PBR-3 精确 BRDF LUT** | Karis 解析近似 → 生成 2D LUT（roughness × ndv）在预滤波阶段烘焙 | 掠射角误差减小；需新增一张 LUT 纹理 |
| **PBR-4 IBL 漫反射质量** | SH9 → 辐照度 cubemap（低分辨率，8×8 face）或 SH 高阶 | 高频环境（窗格）下漫反射不再失真 |

### 第二阶段：材质参数扩展（中成本，高表现力）

| 项 | 做法 | 验收 |
|---|---|---|
| **PBR-5 clearcoat** | 双层 BRDF（基础层 + 清漆层），新增 clearcoat / clearcoatRoughness | 车漆 / 漆面家具样例 |
| **PBR-6 anisotropy** | 各向异性 GGX（切空间切线 + 各向异性参数） | 拉丝金属样例 |
| **PBR-7 transmission / IOR** | 透射项 + 折射 IOR，配合厚度或 backface 采样 | 玻璃 / 水晶球样例 |
| **PBR-8 sheen** | 布料掠射角绒感项 | 布料样例 |

> 这四项需要扩展 `MaterialUniform`（当前 368B）与场景材质声明，属大改动；建议按 5→6→7→8 顺序，每次单独一期。

### 第三阶段：反射系统深化（中~高成本）

| 项 | 做法 | 依赖 |
|---|---|---|
| **PBR-9 多 bounce 平面反射** | RTT 内允许一层反射，递归深度受控（2 层） | G4-P3 |
| **PBR-10 完整时序累积** | GPU 卷积加 ping-pong 历史缓冲 + temporal reprojection | G4-P2/P4 |
| **PBR-11 SSR** | 深度法线 buffer + 屏幕空间 raymarch + 探针回退 | 新 pass + G-buffer |
| **PBR-12 capture 自身反射排除** | 节点标记 `exclude_from_probe_capture` | G4-P2 遗留规划项 |
| **PBR-13 layout_version 强制刷新** | 场景拓扑变化时强制重新捕获 | G4-P2 遗留规划项 |

### 第四阶段：工具链与内容（低~中成本）

| 项 | 做法 |
|---|---|
| **PBR-14 G5 编辑器材质 GUI** | 可视化编辑材质表 / 贴图槽 / 反射配置，避免手写 JSON |
| **PBR-15 G7 内联材质贴图槽** | `ObjectDesc.material` 扩展贴图路径 |
| **PBR-16 材质预设库** | 常见材质（金属/水/玻璃/布料）参数预设资产 |

## 4. 建议的推进顺序

```
第一阶段（物理正确性）→ 第二阶段（材质扩展）→ 第三阶段（反射深化）→ 第四阶段（工具链）
```

理由：第一阶段改动小、收益大、不引入新字段（除 LUT 纹理），是性价比最高的起点；第二阶段为每个新参数单独一期；第三阶段的重头戏 SSR 独立立项；第四阶段随内容需求推进。

## 5. 风险与应对

| 风险 | 应对 |
|---|---|
| BRDF 模型改动破坏零迁移 | 用场景开关或新材质模型枚举，老场景走旧路径 |
| Shader 复杂度上升影响编译 | 每期 naga 校验 + 编译耗时监控 |
| 新贴图/纹理增加 binding | 检查 material bind group 布局（当前 binding 0–13），必要时打包数组 |
| 多 bounce 递归爆炸 | 深度上限 2，且 RTT 内 intensity 递减 |
| 契约计数连锁 | 避免新增 RPC（沿用 G4 建议），编辑器配置统一 G5 |

## 6. 与旧方案 G 清单的关系

| 旧编号 | 状态 |
|---|---|
| G1 金属度贴图 | ✅ 已完成 |
| G2 UV transform / mipmap / 各向异性 | ✅ 已完成 |
| G3 mipmap + 各向异性 | ✅ 已完成 |
| G4 动态/区域探针 | ✅ 已由 G4-P1~P4 反射系统覆盖并超越 |
| G5 编辑器 GUI | ⏳ **PBR-14** |
| G6 脚本批量材质 API | ✅ 已完成 |
| G7 内联材质贴图槽 | ⏳ **PBR-15** |
